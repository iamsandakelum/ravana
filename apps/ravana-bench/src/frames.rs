//! `ravana-bench frames`: the measure window of a scene's runs turned into
//! rows of plan 3.4's table. Each run is a folder the harness archived:
//! the game's log, whose lines read `seconds.millis level component
//! message  name=value...`, and the RAM and commit samples. The window
//! counts from the line saying the presses start, which is when the game
//! opens its input. Within it the per-second meter lines give the frame
//! rate, whose median and 10th percentile the row takes, and the frame
//! times, whose medians, 95th and 99th percentiles are the medians of the
//! seconds', the longest the longest and the frames over 50 and 100 ms
//! the sums; the samples give the peaks of the game's RAM and of the
//! system's commit. The last row is the median of the runs.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

/// The message of the line written when the presses start.
const OPENED: &str = "pressing at set times";

/// The messages of the per-second meter lines.
const METER: &[&str] = &["frames presented", "frame times", "frame rate"];

/// The names a meter line gives each figure under, the first found taken.
const NAMES: Names = Names {
    fps: &["fps"],
    median: &["frame_ms_p50", "median_ms", "p50_ms", "median"],
    p95: &["frame_ms_p95", "p95_ms", "p95"],
    p99: &["frame_ms_p99", "p99_ms", "p99"],
    longest: &["frame_ms_max", "longest_ms", "max_ms", "longest"],
    over_50: &["over_50_ms", "over_50", "over50"],
    over_100: &["over_100_ms", "over_100", "over100"],
};

/// The names of each figure of a meter line.
#[derive(Debug)]
struct Names {
    /// Frames a second.
    fps: &'static [&'static str],
    /// The median frame time in milliseconds.
    median: &'static [&'static str],
    /// The 95th percentile.
    p95: &'static [&'static str],
    /// The 99th percentile.
    p99: &'static [&'static str],
    /// The longest frame.
    longest: &'static [&'static str],
    /// Frames over 50 ms.
    over_50: &'static [&'static str],
    /// Frames over 100 ms.
    over_100: &'static [&'static str],
}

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

/// The leading number of `text`, as `33.3ms` or `30` give it.
fn number(text: &str) -> Option<f64> {
    let end = text
        .find(|character: char| !(character.is_ascii_digit() || matches!(character, '.' | '-')))
        .unwrap_or(text.len());
    text.get(..end)?.parse().ok()
}

/// The first of `names` that `line` gives, as a number.
fn figure(line: &Line<'_>, names: &[&str]) -> Option<f64> {
    names.iter().find_map(|name| {
        line.fields
            .iter()
            .find(|(field, _)| field == name)
            .and_then(|(_, value)| number(value))
    })
}

/// What one second of the meter said.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Second {
    /// Frames a second.
    pub(crate) fps: Option<f64>,
    /// The median frame time in milliseconds.
    pub(crate) median: Option<f64>,
    /// The 95th percentile.
    pub(crate) p95: Option<f64>,
    /// The 99th percentile.
    pub(crate) p99: Option<f64>,
    /// The longest frame.
    pub(crate) longest: Option<f64>,
    /// Frames over 50 ms.
    pub(crate) over_50: Option<f64>,
    /// Frames over 100 ms.
    pub(crate) over_100: Option<f64>,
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
    /// The game's largest working set, in MiB.
    pub(crate) ram: f64,
    /// The system's largest commit, in MiB.
    pub(crate) commit: f64,
}

/// The seconds of the meter in `log`, between `from` and `to` seconds
/// after the presses start.
///
/// # Errors
///
/// Returns an error when the log never says the presses start.
pub(crate) fn seconds(log: &str, (from, to): (f64, f64)) -> Result<Vec<Second>> {
    let lines: Vec<Line<'_>> = log.lines().filter_map(line).collect();
    let opened = lines
        .iter()
        .find(|line| line.message == OPENED)
        .map(|line| line.seconds)
        .context("the log never says the presses start")?;
    let mut out: Vec<(i64, Second)> = Vec::new();
    for line in lines
        .iter()
        .filter(|line| METER.contains(&line.message))
        .filter(|line| (from..to).contains(&(line.seconds - opened)))
    {
        let key = whole_second(line.seconds);
        let at = out
            .iter()
            .position(|(second, _)| *second == key)
            .unwrap_or_else(|| {
                out.push((key, Second::default()));
                out.len() - 1
            });
        let second = &mut out[at].1;
        let take = |slot: &mut Option<f64>, names: &[&str]| {
            if let Some(value) = figure(line, names) {
                *slot = Some(value);
            }
        };
        take(&mut second.fps, NAMES.fps);
        take(&mut second.median, NAMES.median);
        take(&mut second.p95, NAMES.p95);
        take(&mut second.p99, NAMES.p99);
        take(&mut second.longest, NAMES.longest);
        take(&mut second.over_50, NAMES.over_50);
        take(&mut second.over_100, NAMES.over_100);
    }
    Ok(out.into_iter().map(|(_, second)| second).collect())
}

/// The whole second `seconds` falls in.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a log's seconds stay far below 2^63"
)]
fn whole_second(seconds: f64) -> i64 {
    seconds.floor() as i64
}

/// The value at `share` percent of `values`, sorted; 0 for none.
fn percentile(values: &mut [f64], share: usize) -> f64 {
    values.sort_by(f64::total_cmp);
    if values.is_empty() {
        return 0.0;
    }
    let at = (values.len() - 1) * share / 100;
    values.get(at.min(values.len() - 1)).copied().unwrap_or(0.0)
}

/// The row of `seconds` and of the samples in `memory`, a CSV of the
/// harness's sampler.
pub(crate) fn row(seconds: &[Second], memory: &str) -> Row {
    let gather = |pick: fn(&Second) -> Option<f64>| -> Vec<f64> {
        seconds.iter().filter_map(pick).collect()
    };
    let (mut ram, mut commit) = (0.0_f64, 0.0_f64);
    for sample in memory.lines().skip(1) {
        let columns: Vec<f64> = sample
            .split(',')
            .filter_map(|value| value.trim().parse().ok())
            .collect();
        if let (Some(&game), Some(&committed)) = (columns.get(1), columns.get(5)) {
            ram = ram.max(game);
            commit = commit.max(committed);
        }
    }
    Row {
        seconds: seconds.len(),
        fps: percentile(&mut gather(|second| second.fps), 50),
        fps_p10: percentile(&mut gather(|second| second.fps), 10),
        median: percentile(&mut gather(|second| second.median), 50),
        p95: percentile(&mut gather(|second| second.p95), 50),
        p99: percentile(&mut gather(|second| second.p99), 50),
        longest: gather(|second| second.longest)
            .into_iter()
            .fold(0.0, f64::max),
        over_50: gather(|second| second.over_50).iter().sum(),
        over_100: gather(|second| second.over_100).iter().sum(),
        ram,
        commit,
    }
}

/// The median of `rows`, figure by figure.
pub(crate) fn median(rows: &[Row]) -> Row {
    let column =
        |pick: fn(&Row) -> f64| percentile(&mut rows.iter().map(pick).collect::<Vec<_>>(), 50);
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
        ram: column(|row| row.ram),
        commit: column(|row| row.commit),
    }
}

/// `row` as a line of the table, named `name`.
fn shown(name: &str, row: &Row) -> String {
    format!(
        "{name:<28} {:>4} s  fps {:>5.1} p10 {:>5.1}  frame ms median {:>6.1} p95 {:>6.1} p99 {:>6.1} longest {:>7.1}  over 50 ms {:>4} over 100 ms {:>4}  RAM {:>6.0} MiB commit {:>6.0} MiB",
        row.seconds,
        row.fps,
        row.fps_p10,
        row.median,
        row.p95,
        row.p99,
        row.longest,
        row.over_50,
        row.over_100,
        row.ram,
        row.commit
    )
}

/// The game log a run folder holds: the newest `game-*.log` by name.
///
/// # Errors
///
/// Returns an error when the folder holds none.
fn game_log(run: &Path) -> Result<PathBuf> {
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
    let (Some("--window"), Some(window)) = (args.first().map(String::as_str), args.get(1)) else {
        bail!("usage: {usage}");
    };
    let (from, to) = window
        .split_once('-')
        .and_then(|(from, to)| {
            Some((
                from.trim().parse::<f64>().ok()?,
                to.trim().parse::<f64>().ok()?,
            ))
        })
        .with_context(|| format!("the window is <from>-<to> seconds, not {window}"))?;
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
        let row = row(&seconds(&log, (from, to))?, &memory);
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

    use super::{Second, line, median, row, seconds};

    /// A log of a run whose presses start at 10.5 s and whose meter speaks
    /// each second from 11 s to 20 s, at 30 frames a second but for one
    /// slow second.
    fn log() -> String {
        let mut text = String::from(
            "    0.120 INFO  core       Ravana starts\n   10.500 INFO  input      pressing at set times  presses=3\n",
        );
        for second in 11..=20 {
            let (fps, longest) = if second == 15 {
                (20.0, 120.0)
            } else {
                (30.0, 34.0)
            };
            let _ = writeln!(
                text,
                "   {second}.020 INFO  d3d12      frames presented  frames=30  fps={fps:.1}  frame_ms_p50=33.30  frame_ms_p99=34.00  frame_ms_max={longest:.2}"
            );
        }
        text
    }

    /// A line splits into its time, message and fields; another shape is
    /// none.
    #[test]
    fn reads_log_lines() {
        let read =
            line("   12.345 INFO  d3d12      frames presented  frames=30  fps=29.9").unwrap();
        assert!((read.seconds - 12.345).abs() < 1e-9);
        assert_eq!(read.message, "frames presented");
        assert_eq!(read.fields, vec![("frames", "30"), ("fps", "29.9")]);
        assert_eq!(line("no time here"), None);
    }

    /// The window counts from the presses' start, and the row takes the
    /// medians, the 10th percentile, the longest and the peaks of memory.
    #[test]
    fn makes_a_row_of_a_window() {
        let window = seconds(&log(), (2.0, 8.0)).unwrap();
        assert_eq!(window.len(), 6);
        let memory = "seconds,game_ws_mib,game_private_mib,launcher_ws_mib,launcher_private_mib,committed_mib,free_commit_mib\n0,100,50,10,5,20000,30000\n10,9000,8000,10,5,41000,10000\n";
        let made = row(&window, memory);
        assert!((made.fps - 30.0).abs() < 1e-9);
        assert!((made.fps_p10 - 20.0).abs() < 1e-9);
        assert!((made.median - 33.3).abs() < 1e-9);
        assert!((made.longest - 120.0).abs() < 1e-9);
        assert!((made.ram - 9000.0).abs() < 1e-9 && (made.commit - 41000.0).abs() < 1e-9);
        let rows = [
            made.clone(),
            row(
                &[Second {
                    fps: Some(28.0),
                    ..Second::default()
                }],
                "",
            ),
            made,
        ];
        assert!((median(&rows).fps - 30.0).abs() < 1e-9);
        assert!(
            seconds(
                "    1.000 INFO  d3d12      frames presented  fps=30",
                (0.0, 9.0)
            )
            .is_err()
        );
    }
}
