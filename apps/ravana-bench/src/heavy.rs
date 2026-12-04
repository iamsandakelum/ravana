//! `ravana-bench heavy`: the programs the card's time goes to in a scene's
//! runs, for plan A4's hundred heavy programs. The old runtime, run with
//! `RAVANA_GPU_TIMES=1`, logs each second the card's time per frame in all
//! its draws and dispatches and, for the costliest pipelines, the time per
//! frame and the programs that make them up, each a name and a digest. Over
//! the window after the presses start, each program is given the time of
//! every pipeline it is in, and the programs are listed by their share of
//! the card's time, the largest first.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use anyhow::{Context, Result, bail};

use crate::frames::{Line, game_log, line, presses_start};

/// The message of the line giving the card's time in all calls.
const TOTAL: &str = "the card's time in draws and dispatches";

/// The message of the line giving one pipeline's card time.
const ONE: &str = "card time";

/// A program's share of the card's time.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Heavy {
    /// Its digest, as the log names programs.
    pub(crate) digest: String,
    /// Its name in the game's shader archive, where it has one.
    pub(crate) name: String,
    /// The milliseconds per frame of the pipelines it is in, summed over
    /// the seconds of the window.
    pub(crate) time: f64,
    /// That time over the card's time in all calls over the window.
    pub(crate) share: f64,
}

/// The field `name` of `line` as text.
fn text<'a>(line: &Line<'a>, name: &str) -> Option<&'a str> {
    line.fields
        .iter()
        .find(|(field, _)| *field == name)
        .map(|(_, value)| *value)
}

/// The field `name` of `line` as a number.
fn number(line: &Line<'_>, name: &str) -> Option<f64> {
    text(line, name)?.trim().parse().ok()
}

/// The programs of a `programs` field: each `name digest` or `digest`,
/// comma-separated, as (digest, name).
fn programs(field: &str) -> Vec<(String, String)> {
    field
        .split(", ")
        .filter_map(|program| {
            let mut words = program.split_whitespace().rev();
            let digest = words.next()?.to_owned();
            let name = words.rev().collect::<Vec<_>>().join(" ");
            Some((digest, name))
        })
        .collect()
}

/// What a window of runs spent the card's time on.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Ranking {
    /// The programs by their share of the card's time, the largest first.
    pub(crate) programs: Vec<Heavy>,
    /// The card's time per frame in all draws and dispatches, a value a
    /// second of the window.
    pub(crate) frames: Vec<f64>,
}

/// The programs of `logs` by their share of the card's time between `from`
/// and `to` seconds after the presses start, the largest first, with the
/// card's time per frame each second.
///
/// # Errors
///
/// Returns an error when a log never says the presses start.
pub(crate) fn heavy(logs: &[String], (from, to): (f64, f64)) -> Result<Ranking> {
    let mut by_digest: BTreeMap<String, (String, f64)> = BTreeMap::new();
    let mut frames = Vec::new();
    for log in logs {
        let lines: Vec<Line<'_>> = log.lines().filter_map(line).collect();
        let opened = presses_start(&lines).context("a log never says the presses start")?;
        for line in lines
            .iter()
            .filter(|line| (from..to).contains(&(line.seconds - opened)))
        {
            if line.message == TOTAL {
                frames.push(number(line, "ms_per_frame").unwrap_or(0.0));
            } else if line.message == ONE {
                let time = number(line, "ms_per_frame").unwrap_or(0.0);
                for (digest, name) in programs(text(line, "programs").unwrap_or_default()) {
                    let entry = by_digest.entry(digest).or_insert_with(|| (name, 0.0));
                    entry.1 += time;
                }
            }
        }
    }
    let total: f64 = frames.iter().sum();
    let mut programs: Vec<Heavy> = by_digest
        .into_iter()
        .map(|(digest, (name, time))| Heavy {
            digest,
            name,
            time,
            share: if total > 0.0 { time / total } else { 0.0 },
        })
        .collect();
    programs.sort_by(|first, second| second.time.total_cmp(&first.time));
    Ok(Ranking { programs, frames })
}

/// The value at `share` percent of `values`, by the rank below; 0 for none.
fn percentile(values: &[f64], share: usize) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    match sorted.len() {
        0 => 0.0,
        count => sorted
            .get((count - 1) * share / 100)
            .copied()
            .unwrap_or(0.0),
    }
}

/// Runs `ravana-bench heavy` with the arguments after its name: `--window
/// <from>-<to>`, `--top <count>` and the run folders.
///
/// # Errors
///
/// Returns an error for arguments it does not take or a run it cannot read.
pub(crate) fn run(args: &[String]) -> Result<()> {
    let usage = "ravana-bench heavy --window <from>-<to> [--top <count>] <run folder>...";
    let (Some("--window"), Some(span)) = (args.first().map(String::as_str), args.get(1)) else {
        bail!("usage: {usage}");
    };
    let (from, to) = span
        .split_once('-')
        .and_then(|(from, to)| Some((from.trim().parse().ok()?, to.trim().parse().ok()?)))
        .with_context(|| format!("the window is <from>-<to> seconds, not {span}"))?;
    let (top, runs) = match (args.get(2).map(String::as_str), args.get(3)) {
        (Some("--top"), Some(count)) => (
            count.parse().context("the count is a whole number")?,
            &args[4..],
        ),
        _ => (100, &args[2..]),
    };
    if runs.is_empty() {
        bail!("usage: {usage}");
    }
    let logs = runs
        .iter()
        .map(|run| {
            let path = game_log(Path::new(run))?;
            std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))
        })
        .collect::<Result<Vec<String>>>()?;
    let ranking = heavy(&logs, (from, to))?;
    let mut out = format!(
        "the card's time per frame over {} seconds: median {:.2} ms, p90 {:.2} ms\n",
        ranking.frames.len(),
        percentile(&ranking.frames, 50),
        percentile(&ranking.frames, 90)
    );
    for (rank, program) in ranking.programs.iter().take(top).enumerate() {
        let _ = writeln!(
            out,
            "{:>3}  {:>5.1} %  {:>9.3} ms  {}  {}",
            rank + 1,
            program.share * 100.0,
            program.time,
            program.digest,
            program.name
        );
    }
    print!("{out}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{heavy, percentile, programs};

    /// A log whose presses start at 1 s, with two seconds of card times.
    const LOG: &str = "    1.000  INFO   input      pressing at set times  presses=1
    3.000  INFO   d3d12      the card's time in draws and dispatches  ms_per_frame=20.00  calls_per_frame=900
    3.000  INFO   d3d12      card time  ms_per_frame=8.000  calls_per_frame=2.0  call=Draw  programs=VS_Rock 0011, PS_Rock 0022
    3.000  INFO   d3d12      card time  ms_per_frame=2.000  calls_per_frame=1.0  call=Dispatch  programs=CS_Light 0033
    4.000  INFO   d3d12      the card's time in draws and dispatches  ms_per_frame=20.00  calls_per_frame=900
    4.000  INFO   d3d12      card time  ms_per_frame=7.000  calls_per_frame=1.0  call=Dispatch  programs=CS_Light 0033
    9.000  INFO   d3d12      card time  ms_per_frame=50.000  calls_per_frame=1.0  call=Draw  programs=0044";

    /// Programs read as name and digest; each program takes the time of the
    /// pipelines it is in, inside the window only, as a share of the card's.
    #[test]
    fn ranks_programs_by_their_share() {
        assert_eq!(
            programs("VS_Rock 0011, 0044"),
            vec![
                (String::from("0011"), String::from("VS_Rock")),
                (String::from("0044"), String::new())
            ]
        );
        let ranking = heavy(&[String::from(LOG)], (0.0, 5.0)).unwrap();
        assert_eq!(ranking.frames, vec![20.0, 20.0]);
        assert!((percentile(&ranking.frames, 90) - 20.0).abs() < 1e-12);
        let ranked = ranking.programs;
        assert_eq!(ranked.len(), 3);
        assert_eq!(ranked[0].digest, "0033");
        assert!((ranked[0].share - 0.225).abs() < 1e-12);
        assert_eq!(ranked[1].name, "VS_Rock");
        assert!((ranked[1].time - 8.0).abs() < 1e-12);
    }
}
