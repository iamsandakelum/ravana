//! Where Ravana's processor time goes in play, `RAVANA_PLAY_SAMPLES=1`: a
//! profile as `ravana_sys::samples` takes one. Every millisecond or so
//! every thread applying the game's list calls and the submission line's
//! thread, and eight of the game's threads in turn, are each stopped for
//! some 15 microseconds while their registers and stack are copied, the
//! copies walked afterwards. A sample counts in its thread's
//! class: the list threads, the line, the game's threads inside Ravana's
//! calls (a frame of the runtime library on their stack), and the game's
//! threads in their own code; and as busy, or as waiting where it found
//! its thread in a system call that waits. Every ten seconds, and once
//! more for the whole run as the process ends, a line a class tells its
//! busy and waiting shares, its threads busy at once on average and their
//! busy milliseconds a frame, the modules and functions its busy samples
//! stood in, the functions on their stacks and those on its waiting
//! samples' stacks; and a line tells the ticks and the file the run's
//! tally went to, `play-samples-<process>.tsv` in the logs folder, written
//! at each telling for `ravana-bench play-samples` to read.
//!
//! Ravana's functions are named from the runtime library's PDB, looked for
//! in the folder `RAVANA_PLAY_SAMPLES_PDB` names, or that of the file it
//! names, then beside the library, then beside `ravana.exe`
//! (`RAVANA_PROGRAM_DIR`), and taken only where it matches the library;
//! with none, they are told by their offsets in the library, which
//! `ravana-bench play-samples <file> --pdb <PDB>` names afterwards. Off,
//! nothing samples and nothing is loaded.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use ravana_core::switches::{Flag, Rule, Text};
use ravana_sys::samples::names::{Image, Source};
use ravana_sys::samples::profile::{Group, Plan, Profile, Telling, Told};
use ravana_sys::samples::tally::{Report, percent, told};

/// Whether play is sampled: `RAVANA_PLAY_SAMPLES=1`.
static PLAY_SAMPLES: Flag = Flag::new("RAVANA_PLAY_SAMPLES", Rule::OnlyIfOne);

/// The runtime library's PDB, or its folder: `RAVANA_PLAY_SAMPLES_PDB`.
static PDB: Text = Text::new("RAVANA_PLAY_SAMPLES_PDB");

/// The folder `ravana.exe` is in, as the launcher tells the game.
static PROGRAM: Text = Text::new("RAVANA_PROGRAM_DIR");

/// The time between ticks.
const PERIOD: Duration = Duration::from_millis(1);

/// The time between tellings.
const EVERY: Duration = Duration::from_secs(10);

/// The game's threads sampled a tick, in turn.
const GAME_EACH_TICK: usize = 8;

/// The functions each rank of a line tells.
const MOST: usize = 12;

/// How long the process's end waits for the run's telling.
const LAST_WAIT: Duration = Duration::from_secs(3);

/// The classes' names, by number.
const CLASSES: [&str; 4] = ["list", "line", "game_in_ravana", "game"];

/// The class of the threads applying list calls.
const LIST: usize = 0;

/// The class of the submission line's thread.
const LINE: usize = 1;

/// The class of the game's threads inside Ravana's calls.
const GAME_IN_RAVANA: usize = 2;

/// The class of the game's threads in their own code.
const GAME: usize = 3;

/// The profile, while it runs.
static PROFILE: Mutex<Option<Profile>> = Mutex::new(None);

/// Starts sampling play with the switch on, once.
pub(crate) fn start() {
    if !PLAY_SAMPLES.on() {
        return;
    }
    let mut running = PROFILE.lock().unwrap_or_else(PoisonError::into_inner);
    if running.is_some() {
        return;
    }
    let own = (start as fn() as *const ()).expose_provenance();
    let Some(image) = Image::holding(own) else {
        tracing::warn!(target: "host", "play is not sampled: the runtime library's image is not known (RAVANA_PLAY_SAMPLES)");
        return;
    };
    let folders = folders(&image);
    let file = file();
    let plan = Plan {
        classes: CLASSES.map(String::from).to_vec(),
        image,
        folders: folders.clone(),
        period: PERIOD,
        every: EVERY,
        most: MOST,
        file: file.clone(),
        groups: Box::new(groups),
        told: Box::new(hearer(folders, file)),
    };
    match Profile::start(plan) {
        Ok(profile) => *running = Some(profile),
        Err(error) => {
            tracing::warn!(target: "host", %error, "play is not sampled: its thread could not start (RAVANA_PLAY_SAMPLES)");
        }
    }
}

/// Ends the sampling, if it runs, once its telling of the whole run is
/// given, waiting [`LAST_WAIT`] at most.
pub(crate) fn finish() {
    let profile = PROFILE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    if let Some(profile) = profile
        && !profile.finish(LAST_WAIT)
    {
        tracing::warn!(target: "host", "the play samples of the whole run were not told in time (RAVANA_PLAY_SAMPLES)");
    }
}

/// The groups sampled: the threads applying list calls and the line's
/// thread every tick, and the game's live threads a few a tick in turn,
/// counted apart by whether a frame of the runtime library is on their
/// stack.
fn groups() -> Vec<Group> {
    vec![
        Group {
            class: LIST,
            elsewhere: None,
            threads: ravana_graphics::list::thin::thread_ids(),
            each_tick: None,
        },
        Group {
            class: LINE,
            elsewhere: None,
            threads: ravana_graphics::queue::jobs::line_thread()
                .into_iter()
                .collect(),
            each_tick: None,
        },
        Group {
            class: GAME_IN_RAVANA,
            elsewhere: Some(GAME),
            threads: ravana_platform::kernel::placing::live_ids(),
            each_tick: Some(GAME_EACH_TICK),
        },
    ]
}

/// The folders the runtime library's PDB is looked for in: the one
/// `RAVANA_PLAY_SAMPLES_PDB` names, or that of the file it names; the
/// library's own; and `ravana.exe`'s.
fn folders(image: &Image) -> Vec<PathBuf> {
    let named = PDB.get().map(PathBuf::from).map(|path| {
        if path.is_file() {
            path.parent().map_or_else(PathBuf::new, Path::to_path_buf)
        } else {
            path
        }
    });
    let beside = image.path.parent().map(Path::to_path_buf);
    let program = PROGRAM.get().map(PathBuf::from);
    let mut folders: Vec<PathBuf> = Vec::new();
    for folder in [named, beside, program].into_iter().flatten() {
        if !folder.as_os_str().is_empty() && !folders.contains(&folder) {
            folders.push(folder);
        }
    }
    folders
}

/// The file the run's tally goes to: `play-samples-<process>.tsv` in the
/// folder of the log the launcher named, else in the logs folder; none
/// where neither is known.
fn file() -> Option<PathBuf> {
    let folder = std::env::var_os("RAVANA_LOG_FILE")
        .map(PathBuf::from)
        .and_then(|log| log.parent().map(Path::to_path_buf))
        .or_else(|| {
            ravana_core::Config::load(&ravana_core::ConfigOverrides::default())
                .ok()
                .map(|config| config.logs_dir())
        })?;
    Some(folder.join(format!("play-samples-{}.tsv", std::process::id())))
}

/// What hears the profile's tellings, the PDB looked for in `folders` and
/// the tally written to `file`: the start said, then each telling's lines
/// with the frames the game presented in the time it covers.
fn hearer(folders: Vec<PathBuf>, file: Option<PathBuf>) -> impl FnMut(Told<'_>) + Send {
    let first = ravana_graphics::queue::presents();
    let mut last = first;
    move |told| match told {
        Told::Started(source) => said_started(source, &folders, file.as_deref()),
        Told::Window(telling) => {
            let now = ravana_graphics::queue::presents();
            say(telling, now.saturating_sub(last), false);
            last = now;
        }
        Told::End(telling) => {
            say(
                telling,
                ravana_graphics::queue::presents().saturating_sub(first),
                true,
            );
        }
    }
}

/// Says that play is sampled, where Ravana's names come from by `source`,
/// with the `folders` looked in, and where the tally goes.
fn said_started(source: &Source, folders: &[PathBuf], file: Option<&Path>) {
    let looked: Vec<String> = folders
        .iter()
        .map(|folder| folder.display().to_string())
        .collect();
    let file = file.map_or_else(|| String::from("none"), |file| file.display().to_string());
    match source {
        Source::Pdb(pdb) => {
            tracing::info!(target: "host", pdb = %pdb.display(), %file, "play is sampled: every millisecond or so the list threads, the line's thread and eight of the game's threads in turn are stopped for their stacks, Ravana's functions named from its PDB; a line a class every ten seconds and for the whole run at its end, and the run's tally written to the file at each (RAVANA_PLAY_SAMPLES)");
        }
        Source::Exports | Source::Nothing => {
            tracing::warn!(target: "host", looked = %looked.join(";"), %file, "play is sampled, but no PDB matching the runtime library was found: its functions are told as offsets in it; set RAVANA_PLAY_SAMPLES_PDB to the build's ravana_runtime.pdb, or name them afterwards with ravana-bench play-samples <file> --pdb <ravana_runtime.pdb> (RAVANA_PLAY_SAMPLES)");
        }
    }
}

/// Logs `telling`, of `frames` frames, a line a class and one of the
/// ticks; `whole` for the whole run's.
#[expect(
    clippy::cast_precision_loss,
    reason = "a run's ticks are far below 2^52"
)]
fn say(telling: &Telling, frames: u64, whole: bool) {
    for report in &telling.reports {
        say_class(&Line::of(report, telling, frames), whole);
    }
    let written = match &telling.written {
        Some(Ok(file)) => file.display().to_string(),
        Some(Err(error)) => format!("not written: {error}"),
        None => String::from("none"),
    };
    let tick_us = telling.tick_nanos as f64 / 1000.0;
    tracing::info!(
        target: "host",
        whole,
        seconds = format_args!("{:.1}", telling.seconds),
        frames,
        ticks = telling.ticks,
        ticks_a_second = format_args!("{:.0}", telling.ticks as f64 / telling.seconds.max(0.001)),
        tick_us = format_args!("{tick_us:.0}"),
        file = %written,
        "the play samples' ticks, the time the sampling thread took each, and the run's tally (RAVANA_PLAY_SAMPLES)"
    );
}

/// A class's line, its figures formatted.
#[derive(Debug, PartialEq, Eq)]
struct Line {
    /// The class's name.
    class: &'static str,
    /// Its samples walked.
    samples: u64,
    /// Its samples that could not stop or read their thread.
    missed: u64,
    /// Its busy share.
    busy_pct: String,
    /// Its threads busy at once, on average.
    busy_threads: String,
    /// Its threads' busy milliseconds a frame, `-` with no frame.
    busy_ms_a_frame: String,
    /// The microseconds a sample stopped its thread, on average.
    stopped_us: String,
    /// The modules its busy samples stood in.
    modules: String,
    /// The functions its busy samples stood in.
    innermost: String,
    /// The functions on its busy samples' stacks.
    anywhere: String,
    /// The functions left out of `anywhere` as on nearly every stack.
    on_every_stack: usize,
    /// The functions on its waiting samples' stacks.
    waits: String,
}

impl Line {
    /// The line of `report`, a class's of `telling`, which covers `frames`
    /// frames: its threads busy at once are its busy samples' ticks over
    /// the telling's, and their busy milliseconds those ticks at the
    /// telling's measured tick a frame.
    #[expect(
        clippy::cast_precision_loss,
        reason = "a run's samples and ticks are far below 2^52"
    )]
    fn of(report: &Report, telling: &Telling, frames: u64) -> Self {
        let counts = report.counts;
        let ticks = telling.ticks.max(1) as f64;
        let busy_ticks = counts.busy_weight as f64 / 1000.0;
        let busy_seconds = busy_ticks * telling.seconds / ticks;
        let stopped_us = counts.stopped as f64 / counts.walked.max(1) as f64 / 1000.0;
        Self {
            class: CLASSES.get(report.class).copied().unwrap_or("?"),
            samples: counts.walked,
            missed: counts.missed,
            busy_pct: percent(counts.busy(), counts.walked),
            busy_threads: format!("{:.2}", busy_ticks / ticks),
            busy_ms_a_frame: if frames == 0 {
                String::from("-")
            } else {
                format!("{:.1}", busy_seconds * 1000.0 / frames as f64)
            },
            stopped_us: format!("{stopped_us:.1}"),
            modules: told(&report.modules, counts.busy()),
            innermost: told(&report.innermost, counts.busy()),
            anywhere: told(&report.anywhere, counts.busy()),
            on_every_stack: report.on_every_stack,
            waits: told(&report.waits, counts.waiting),
        }
    }
}

/// Logs a class's `line`, of the last ten seconds or of the `whole` run.
fn say_class(line: &Line, whole: bool) {
    if whole {
        tracing::info!(target: "host", class = line.class, samples = line.samples, missed = line.missed, busy_pct = %line.busy_pct, busy_threads = %line.busy_threads, busy_ms_a_frame = %line.busy_ms_a_frame, stopped_us = %line.stopped_us, modules_pct = %line.modules, innermost_pct = %line.innermost, anywhere_pct = %line.anywhere, on_every_stack = line.on_every_stack, waits_pct = %line.waits, "where a class of threads spent the whole run: the modules and functions its busy samples stood in, the functions on their stacks, those on nearly every one left out, and the functions on its waiting samples' stacks, each with its share (RAVANA_PLAY_SAMPLES)");
    } else {
        tracing::info!(target: "host", class = line.class, samples = line.samples, missed = line.missed, busy_pct = %line.busy_pct, busy_threads = %line.busy_threads, busy_ms_a_frame = %line.busy_ms_a_frame, stopped_us = %line.stopped_us, modules_pct = %line.modules, innermost_pct = %line.innermost, anywhere_pct = %line.anywhere, on_every_stack = line.on_every_stack, waits_pct = %line.waits, "where a class of threads spent the last ten seconds: the modules and functions its busy samples stood in, the functions on their stacks, those on nearly every one left out, and the functions on its waiting samples' stacks, each with its share (RAVANA_PLAY_SAMPLES)");
    }
}

#[cfg(test)]
mod tests {
    use ravana_sys::samples::profile::Telling;
    use ravana_sys::samples::tally::{Counts, Ranked, Report};

    use super::Line;

    /// A class's line tells its threads busy at once from the ticks its
    /// busy samples stand for, and their milliseconds a frame at the
    /// telling's measured tick; a telling without frames tells none, and
    /// the ranks keep the shares of the busy and waiting samples.
    #[test]
    fn lines_tell_threads_and_milliseconds() {
        let report = Report {
            class: 0,
            counts: Counts {
                walked: 4000,
                waiting: 1000,
                missed: 2,
                weight: 4_000_000,
                busy_weight: 3_000_000,
                stopped: 60_000_000,
            },
            modules: vec![Ranked {
                name: String::from("ravana_runtime.dll"),
                count: 2700,
            }],
            innermost: vec![Ranked {
                name: String::from("ravana_graphics::draw::run::list_words"),
                count: 600,
            }],
            anywhere: Vec::new(),
            waits: vec![Ranked {
                name: String::from("std::sync::Condvar::wait"),
                count: 500,
            }],
            on_every_stack: 3,
        };
        let telling = Telling {
            reports: Vec::new(),
            seconds: 2.0,
            ticks: 1000,
            tick_nanos: 0,
            written: None,
        };
        let line = Line::of(&report, &telling, 50);
        assert_eq!(line.class, "list");
        assert_eq!(line.busy_pct, "75.0");
        assert_eq!(line.busy_threads, "3.00");
        assert_eq!(line.busy_ms_a_frame, "120.0");
        assert_eq!(line.stopped_us, "15.0");
        assert_eq!(line.modules, "ravana_runtime.dll:90.0");
        assert_eq!(line.innermost, "draw::run::list_words:20.0");
        assert_eq!(line.waits, "sync::Condvar::wait:50.0");
        assert_eq!(line.on_every_stack, 3);
        assert_eq!(Line::of(&report, &telling, 0).busy_ms_a_frame, "-");
    }
}
