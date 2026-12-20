//! `ravana-bench layer [<folder or file>...] --translator <command>
//! [--validator <command>] [--seconds <n>] [--keep <folder>] [--only
//! <names>]`: the offline check of the D3D12-to-Vulkan layer's translator.
//! Each program Ravana hands the card is given to that translator, built
//! as a program of its own, as the layer would give it on Linux, run apart
//! with a time limit, and its output to a validator of Vulkan's shader
//! code where one is named. A game folder's programs are translated as
//! under the compatibility layer, with `--rdna` as for an RDNA card and
//! with `--capped` for a capped view heap; any other folder, and its
//! folders, is searched for kept translations, as Ravana's cache holds
//! them, and PC containers; Ravana's built-in replacements are always
//! checked. In a command, `{in}` names the program's file and `{out}` the
//! file the translator writes, both in the folder the command runs in, so
//! a translator started through another system's shell finds them by
//! name; with no `{in}` the program's file comes last. The programs the
//! translator fails, crashes on, takes past the limit or writes nothing
//! for, and those whose output the validator refuses, are kept in the
//! folder with what was said, the rest deleted, and the report, written
//! there too, names each.

use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use ravana_programs::archive::{self, Record};
use ravana_programs::cache;
use ravana_programs::container::{Container, Tag};
use ravana_programs::emit::translate::{Options, translate};
use ravana_programs::replace::{self, BuiltIn};

use crate::lowering;

/// The game's shader archive, in its folder.
const ARCHIVE: &str = "shaders.rpf";

/// What stands for the program's file in a command.
const INPUT: &str = "{in}";

/// What stands for the file the translator writes in a command.
const OUTPUT: &str = "{out}";

/// The seconds a command may take on one program unless `--seconds` says.
const SECONDS: u64 = 60;

/// The first bytes of a kept translation's file.
const KEPT: &[u8] = b"RVPG";

/// The first bytes of a container.
const CONTAINER: &[u8] = b"DXBC";

/// The longest wait between two looks at a running command.
const LONGEST_LOOK: Duration = Duration::from_millis(20);

/// How many of the slowest translations the report names.
const SLOWEST: usize = 10;

/// The most characters of what a command said that the report keeps.
const SAID: usize = 200;

/// The report's file, in the folder the programs are kept in.
const REPORT: &str = "report.txt";

/// What the command line asks.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Asked {
    /// The folders and files the programs come from.
    sources: Vec<PathBuf>,
    /// The translator's command, word by word.
    translator: Vec<String>,
    /// The validator's command, word by word, where one is named.
    validator: Option<Vec<String>>,
    /// The longest a command may take on one program.
    limit: Duration,
    /// The folder the programs are written to and kept in, where named.
    keep: Option<PathBuf>,
    /// The starts of the names of the programs to check alone; all where
    /// empty.
    only: Vec<String>,
}

/// Where a program to check is found.
#[derive(Debug)]
enum Found<'a> {
    /// A record of the game's shader archive, translated when taken.
    Record(Record<'a>),
    /// A file: a kept translation or a container.
    File(PathBuf),
    /// One of the replacements built into Ravana.
    BuiltIn(&'static BuiltIn),
}

/// A program to check.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Program {
    /// Its name: the console program's short hash, a kept translation's
    /// or a container's file name.
    name: String,
    /// Its kind, in a word.
    kind: &'static str,
    /// Where it comes from.
    from: String,
    /// Its PC container.
    container: Vec<u8>,
}

/// What a place to look gave.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Taken {
    /// A program to check.
    Program(Program),
    /// A translation refused, by Ravana's translator or as kept.
    Refused,
    /// Nothing to check.
    Nothing,
}

/// How a program fared.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
    /// The translator took it and the validator, where named, its output.
    Passed,
    /// The translator ended with a failure: its code and the last of what
    /// it said.
    Failed(String),
    /// The translator did not end within the limit and was stopped.
    TimedOut,
    /// The translator ended well but wrote nothing.
    NoOutput,
    /// The validator refused the output, or did not end within the limit:
    /// what it said.
    Invalid(String),
}

impl Outcome {
    /// Its heading in the report.
    const fn heading(&self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed(_) => "failed",
            Self::TimedOut => "timed out",
            Self::NoOutput => "wrote nothing",
            Self::Invalid(_) => "invalid",
        }
    }
}

/// A program checked.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Checked {
    /// Its name.
    name: String,
    /// Its kind, in a word.
    kind: &'static str,
    /// Where it comes from.
    from: String,
    /// How it fared.
    outcome: Outcome,
    /// How long the translator took.
    taken: Duration,
}

/// How a command ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ended {
    /// It ended with this code; none where the system gave none.
    Code(Option<i32>),
    /// It ran past the limit and was stopped.
    Stopped,
}

/// What a whole check found.
#[derive(Debug, Default)]
struct Tally {
    /// The programs checked.
    checked: Vec<Checked>,
    /// The translations refused before the check.
    refused: u64,
}

/// Runs the check `args` asks and prints its report.
///
/// # Errors
///
/// Returns why the arguments are wrong, a folder cannot be read or made, a
/// command cannot start, or how many programs did not pass.
pub(crate) fn run(args: &[String]) -> Result<()> {
    let asked = asked(args)?;
    lowering::tell_layer();
    let archives = archives(&asked.sources)?;
    let mut places: Vec<Found<'_>> = archives
        .iter()
        .flat_map(|data| archive::records(data).map(Found::Record))
        .collect();
    for source in &asked.sources {
        if !source.join(ARCHIVE).is_file() {
            places.extend(files(source)?.into_iter().map(Found::File));
        }
    }
    places.extend(replace::BUILT_IN.iter().map(Found::BuiltIn));
    let (folder, named) = match &asked.keep {
        Some(folder) => (folder.clone(), true),
        None => (
            std::env::temp_dir().join(format!("ravana-layer-{}", std::process::id())),
            false,
        ),
    };
    std::fs::create_dir_all(&folder).with_context(|| format!("making {}", folder.display()))?;
    let began = Instant::now();
    let found = check_all(&places, &asked, &folder, &lowering::card_options())?;
    let report = report(&found, &asked, began.elapsed(), &folder);
    print!("{report}");
    std::fs::write(folder.join(REPORT), &report)
        .with_context(|| format!("writing the report in {}", folder.display()))?;
    let failed = found
        .checked
        .iter()
        .filter(|checked| checked.outcome != Outcome::Passed)
        .count();
    if failed > 0 {
        bail!(
            "{failed} of {} programs did not pass; kept in {}",
            found.checked.len(),
            folder.display()
        );
    }
    if !named {
        let _ = std::fs::remove_dir_all(&folder);
    }
    Ok(())
}

/// What `args`, after the command's name, ask.
///
/// # Errors
///
/// Refuses a flag without its value, a number that is none, a command
/// that is empty, no translator, and a validator where the translator
/// names no file it writes.
fn asked(args: &[String]) -> Result<Asked> {
    let mut sources = Vec::new();
    let mut translator = None;
    let mut validator = None;
    let mut limit = Duration::from_secs(SECONDS);
    let mut keep = None;
    let mut only = Vec::new();
    let mut words = args.iter();
    while let Some(word) = words.next() {
        let mut value = || {
            words
                .next()
                .with_context(|| format!("{word} wants a value"))
        };
        match word.as_str() {
            "--translator" => translator = Some(command(value()?)?),
            "--validator" => validator = Some(command(value()?)?),
            "--seconds" => {
                let text = value()?;
                let seconds: u64 = text
                    .parse()
                    .ok()
                    .filter(|&seconds| seconds > 0)
                    .with_context(|| format!("--seconds wants a number of seconds, not {text}"))?;
                limit = Duration::from_secs(seconds);
            }
            "--keep" => keep = Some(PathBuf::from(value()?)),
            "--only" => only.extend(
                value()?
                    .split(',')
                    .map(|name| name.trim().to_ascii_lowercase())
                    .filter(|name| !name.is_empty()),
            ),
            _ => sources.push(PathBuf::from(word)),
        }
    }
    let translator = translator.context("--translator names the command to check with")?;
    if validator.is_some() && !translator.iter().any(|word| word.contains(OUTPUT)) {
        bail!(
            "a validator reads what the translator writes: name that file {OUTPUT} in its command"
        );
    }
    Ok(Asked {
        sources,
        translator,
        validator,
        limit,
        keep,
        only,
    })
}

/// The words of the command `text`, split at spaces outside double quotes,
/// the quotes left out.
///
/// # Errors
///
/// Refuses a command of no words.
fn command(text: &str) -> Result<Vec<String>> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    let mut begun = false;
    for character in text.chars() {
        match character {
            '"' => {
                quoted = !quoted;
                begun = true;
            }
            space if space.is_whitespace() && !quoted => {
                if begun {
                    words.push(std::mem::take(&mut word));
                    begun = false;
                }
            }
            other => {
                word.push(other);
                begun = true;
            }
        }
    }
    if begun {
        words.push(word);
    }
    if words.is_empty() {
        bail!("an empty command");
    }
    Ok(words)
}

/// The words of `command` with `{in}` as `input` and `{out}` as `output`
/// wherever they stand, `input` last where `{in}` stands nowhere.
fn filled(command: &[String], input: &str, output: &str) -> Vec<String> {
    let mut words: Vec<String> = command
        .iter()
        .map(|word| word.replace(INPUT, input).replace(OUTPUT, output))
        .collect();
    if !command.iter().any(|word| word.contains(INPUT)) {
        words.push(input.to_owned());
    }
    words
}

/// The shader archives of the game folders among `sources`, read whole.
///
/// # Errors
///
/// Returns why an archive cannot be read.
fn archives(sources: &[PathBuf]) -> Result<Vec<Vec<u8>>> {
    sources
        .iter()
        .map(|source| source.join(ARCHIVE))
        .filter(|path| path.is_file())
        .map(|path| std::fs::read(&path).with_context(|| format!("reading {}", path.display())))
        .collect()
}

/// The files under `source`, a file itself or a folder searched with its
/// folders, in name order.
///
/// # Errors
///
/// Returns why `source` or a folder under it cannot be read.
fn files(source: &Path) -> Result<Vec<PathBuf>> {
    if source.is_file() {
        return Ok(vec![source.to_path_buf()]);
    }
    let mut found = Vec::new();
    let mut folders = vec![source.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let entries =
            std::fs::read_dir(&folder).with_context(|| format!("reading {}", folder.display()))?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
            } else {
                found.push(path);
            }
        }
    }
    found.sort();
    Ok(found)
}

/// The first 16 hex digits of the BLAKE3 hash of `data`, as the log names
/// programs.
fn short_of(data: &[u8]) -> String {
    blake3::hash(data).as_bytes()[..8]
        .iter()
        .fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

/// The kind of the program the PC container `container` holds, in a word;
/// none where it is no container of a DXIL program.
fn kind_of(container: &[u8]) -> Option<&'static str> {
    let parsed = Container::parse(container).ok()?;
    let part = parsed.part(Tag::DXIL)?;
    let version = u32::from_le_bytes(part.get(..4)?.try_into().ok()?);
    match version >> 16 {
        0 => Some("pixel"),
        1 => Some("vertex"),
        2 => Some("geometry"),
        5 => Some("compute"),
        13 => Some("mesh"),
        _ => None,
    }
}

/// The program `found` gives, translated with `options` where it is a
/// record of the game's archive.
fn take(found: &Found<'_>, options: &Options) -> Taken {
    match found {
        Found::Record(record) => {
            let Ok(data) = record.unpack() else {
                return Taken::Nothing;
            };
            match translate(&data, options) {
                Ok(program) => program_of(
                    short_of(&data),
                    record.name.unwrap_or("the game's archive").to_owned(),
                    program.finished.container,
                ),
                Err(_) => Taken::Refused,
            }
        }
        Found::File(path) => file_program(path),
        Found::BuiltIn((short, stage, _, container)) => program_of(
            format!("{short}.{stage}"),
            String::from("a built-in replacement"),
            container.to_vec(),
        ),
    }
}

/// The program of `container`, named `name`, from `from`; nothing where
/// `container` holds no DXIL program.
fn program_of(name: String, from: String, container: Vec<u8>) -> Taken {
    match kind_of(&container) {
        Some(kind) => Taken::Program(Program {
            name,
            kind,
            from,
            container,
        }),
        None => Taken::Nothing,
    }
}

/// The program the file at `path` holds: a kept translation's, or a PC
/// container; a refusal where it keeps one, and nothing for any other
/// file.
fn file_program(path: &Path) -> Taken {
    let Ok(data) = std::fs::read(path) else {
        return Taken::Nothing;
    };
    let file = path
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    let name = file
        .strip_suffix(".bin")
        .or_else(|| file.strip_suffix(".dxil"))
        .unwrap_or(&file)
        .to_owned();
    let from = path.display().to_string();
    if data.starts_with(KEPT) {
        return match cache::decode(&data) {
            Some(Ok(program)) => program_of(name, from, program.finished.container),
            Some(Err(_)) => Taken::Refused,
            None => Taken::Nothing,
        };
    }
    if data.starts_with(CONTAINER) {
        return program_of(name, from, data);
    }
    Taken::Nothing
}

/// Checks every program `places` give, as `asked` says, in `folder`, on
/// as many threads as `RAVANA_BENCH_WORKERS` gives; a container met twice
/// is checked once.
///
/// # Errors
///
/// Returns why a program's file cannot be written or a command cannot
/// start.
fn check_all(
    places: &[Found<'_>],
    asked: &Asked,
    folder: &Path,
    options: &Options,
) -> Result<Tally> {
    let next = AtomicUsize::new(0);
    let seen = Mutex::new(HashSet::new());
    let found = Mutex::new(Tally::default());
    let failure = Mutex::new(None);
    std::thread::scope(|scope| {
        for _ in 0..crate::corpus::workers().min(places.len().max(1)) {
            scope.spawn(|| {
                while let Some(place) = places.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let program = match take(place, options) {
                        Taken::Program(program) => program,
                        Taken::Refused => {
                            found.lock().unwrap_or_else(PoisonError::into_inner).refused += 1;
                            continue;
                        }
                        Taken::Nothing => continue,
                    };
                    let wanted = asked.only.is_empty()
                        || asked
                            .only
                            .iter()
                            .any(|start| program.name.to_ascii_lowercase().starts_with(start));
                    if !wanted
                        || !seen
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .insert(blake3::hash(&program.container))
                    {
                        continue;
                    }
                    match check(&program, asked, folder) {
                        Ok(checked) => found
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .checked
                            .push(checked),
                        Err(error) => {
                            failure
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner)
                                .get_or_insert(error);
                            next.store(places.len(), Ordering::Relaxed);
                        }
                    }
                }
            });
        }
    });
    if let Some(error) = failure.into_inner().unwrap_or_else(PoisonError::into_inner) {
        return Err(error);
    }
    let mut found = found.into_inner().unwrap_or_else(PoisonError::into_inner);
    found
        .checked
        .sort_by(|a, b| (a.kind, &a.name).cmp(&(b.kind, &b.name)));
    Ok(found)
}

/// Checks `program` as `asked` says, in `folder`: its container written
/// there, the translator run on it, then the validator on what it wrote;
/// the files of a program that passed are deleted after.
///
/// # Errors
///
/// Returns why the container cannot be written or a command cannot start.
fn check(program: &Program, asked: &Asked, folder: &Path) -> Result<Checked> {
    let input = format!("{}.dxil", program.name);
    let output = format!("{}.spv", program.name);
    let log = folder.join(format!("{}.txt", program.name));
    let checked_log = folder.join(format!("{}.validator.txt", program.name));
    std::fs::write(folder.join(&input), &program.container)
        .with_context(|| format!("writing {input} in {}", folder.display()))?;
    let _ = std::fs::remove_file(folder.join(&output));
    let began = Instant::now();
    let ended = run_in(
        folder,
        &filled(&asked.translator, &input, &output),
        &log,
        asked.limit,
    )
    .with_context(|| format!("starting {}", asked.translator[0]))?;
    let taken = began.elapsed();
    let writes = asked.translator.iter().any(|word| word.contains(OUTPUT));
    let outcome = match ended {
        Ended::Stopped => Outcome::TimedOut,
        Ended::Code(code) if code != Some(0) => Outcome::Failed(said(&log, code)),
        Ended::Code(_)
            if writes
                && !std::fs::metadata(folder.join(&output)).is_ok_and(|meta| meta.len() > 0) =>
        {
            Outcome::NoOutput
        }
        Ended::Code(_) => match &asked.validator {
            Some(validator) => {
                match run_in(
                    folder,
                    &filled(validator, &output, &output),
                    &checked_log,
                    asked.limit,
                )
                .with_context(|| format!("starting {}", validator[0]))?
                {
                    Ended::Code(Some(0)) => Outcome::Passed,
                    Ended::Code(code) => Outcome::Invalid(said(&checked_log, code)),
                    Ended::Stopped => Outcome::Invalid(format!(
                        "the validator took longer than {} s",
                        asked.limit.as_secs()
                    )),
                }
            }
            None => Outcome::Passed,
        },
    };
    if outcome == Outcome::Passed {
        for file in [folder.join(&input), folder.join(&output), log, checked_log] {
            let _ = std::fs::remove_file(file);
        }
    }
    Ok(Checked {
        name: program.name.clone(),
        kind: program.kind,
        from: program.from.clone(),
        outcome,
        taken,
    })
}

/// Runs `words` in `folder`, its output and errors into `log` and nothing
/// on its input, stopping it once it runs past `limit`. A program named by
/// a relative path with a folder in it is found from the current folder.
///
/// # Errors
///
/// Returns why the log cannot be made or the command cannot start.
fn run_in(folder: &Path, words: &[String], log: &Path, limit: Duration) -> std::io::Result<Ended> {
    let Some((program, args)) = words.split_first() else {
        return Err(std::io::Error::other("an empty command"));
    };
    let program = Path::new(program);
    let program = if program.is_relative() && program.components().count() > 1 {
        std::path::absolute(program)?
    } else {
        program.to_path_buf()
    };
    let out = File::create(log)?;
    let errors = out.try_clone()?;
    let mut child = Command::new(program)
        .args(args)
        .current_dir(folder)
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(errors)
        .spawn()?;
    let began = Instant::now();
    let mut look = Duration::from_millis(1);
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Ended::Code(status.code()));
        }
        if began.elapsed() >= limit {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(Ended::Stopped);
        }
        std::thread::sleep(look);
        look = (look * 2).min(LONGEST_LOOK);
    }
}

/// The code `code` and what `log` holds of why: its first line that says
/// `error`, in any case, else its last line that is not blank, cut to
/// [`SAID`] characters.
fn said(log: &Path, code: Option<i32>) -> String {
    let code = match code {
        Some(code) if code < 0 => format!("exit {:#010x}", code.cast_unsigned()),
        Some(code) => format!("exit {code}"),
        None => String::from("ended by a signal"),
    };
    let text =
        std::fs::read(log).map_or_default(|bytes| String::from_utf8_lossy(&bytes).into_owned());
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let why = lines
        .iter()
        .find(|line| line.to_ascii_lowercase().contains("error"))
        .or(lines.last());
    match why {
        Some(line) => format!("{code}: {}", line.chars().take(SAID).collect::<String>()),
        None => code,
    }
}

/// The report of `found`, checked as `asked` says in `taken`, its programs
/// kept in `folder`: the counts, by kind too, each program that did not
/// pass under its outcome with where it came from and what was said, and
/// the slowest translations.
fn report(found: &Tally, asked: &Asked, taken: Duration, folder: &Path) -> String {
    let mut out = String::new();
    let count = |outcome: &str| {
        found
            .checked
            .iter()
            .filter(|checked| checked.outcome.heading() == outcome)
            .count()
    };
    let _ = writeln!(
        out,
        "layer check: {} programs in {:.1} s, {} passed, {} failed, {} timed out past {} s, {} wrote nothing, {} invalid; {} translations refused before",
        found.checked.len(),
        taken.as_secs_f64(),
        count("passed"),
        count("failed"),
        count("timed out"),
        asked.limit.as_secs(),
        count("wrote nothing"),
        count("invalid"),
        found.refused,
    );
    let mut kinds: BTreeMap<&str, [usize; 2]> = BTreeMap::new();
    for checked in &found.checked {
        let counts = kinds.entry(checked.kind).or_default();
        counts[0] += 1;
        counts[1] += usize::from(checked.outcome == Outcome::Passed);
    }
    for (kind, [all, passed]) in &kinds {
        let _ = writeln!(out, "  {kind}: {passed} of {all} passed");
    }
    for heading in ["failed", "timed out", "wrote nothing", "invalid"] {
        let listed: Vec<&Checked> = found
            .checked
            .iter()
            .filter(|checked| checked.outcome.heading() == heading)
            .collect();
        if listed.is_empty() {
            continue;
        }
        let _ = writeln!(out, "{heading}:");
        for checked in listed {
            let _ = write!(
                out,
                "  {} {} from {}",
                checked.name, checked.kind, checked.from
            );
            match &checked.outcome {
                Outcome::Failed(said) | Outcome::Invalid(said) => {
                    let _ = writeln!(out, ": {said}");
                }
                Outcome::Passed | Outcome::TimedOut | Outcome::NoOutput => {
                    let _ = writeln!(out);
                }
            }
        }
    }
    let mut slowest: Vec<&Checked> = found.checked.iter().collect();
    slowest.sort_by_key(|checked| std::cmp::Reverse(checked.taken));
    let _ = writeln!(out, "slowest:");
    for checked in slowest.into_iter().take(SLOWEST) {
        let _ = writeln!(
            out,
            "  {} {} {:.0} ms",
            checked.name,
            checked.kind,
            checked.taken.as_secs_f64() * 1000.0
        );
    }
    let _ = writeln!(out, "kept in {}", folder.display());
    out
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use ravana_programs::cache;
    use ravana_programs::dxil::container::Kind;
    use ravana_programs::emit::program::Finished;
    use ravana_programs::emit::translate::HostProgram;
    use ravana_programs::replace;

    use super::{
        Asked, Checked, Found, Outcome, Program, Taken, Tally, asked, check_all, command,
        file_program, filled, report, take,
    };

    /// The SPIR-V magic word, as its first four bytes.
    const MAGIC: [u8; 4] = 0x0723_0203_u32.to_le_bytes();

    /// The stand-in translator's behaviour for the program `bytes` holds,
    /// its exit code: `fail` says why and fails, `hang` sleeps past any
    /// limit, `none` writes nothing, `junk` writes what is no SPIR-V, and
    /// any other writes SPIR-V.
    fn stand_in_for(bytes: &[u8], output: &Path) -> i32 {
        match bytes {
            b"fail" => {
                eprintln!("\nthe stand-in refuses this program");
                3
            }
            b"hang" => {
                std::thread::sleep(Duration::from_secs(600));
                0
            }
            b"none" => 0,
            b"junk" => {
                std::fs::write(output, b"no code").unwrap();
                0
            }
            _ => {
                std::fs::write(output, [MAGIC.as_slice(), b"code"].concat()).unwrap();
                0
            }
        }
    }

    /// The argument this process was given that ends with `suffix`.
    fn argument(suffix: &str) -> Option<PathBuf> {
        std::env::args()
            .skip(1)
            .find(|arg| arg.ends_with(suffix))
            .map(PathBuf::from)
    }

    /// The stand-in for the layer's translator: given a `.dxil` file and a
    /// `.spv` file, acts as [`stand_in_for`] says and ends the process;
    /// run in the suite, given neither, it does nothing.
    #[test]
    fn stand_in() {
        let (Some(input), Some(output)) = (argument(".dxil"), argument(".spv")) else {
            return;
        };
        let code = stand_in_for(&std::fs::read(input).unwrap(), &output);
        std::process::exit(code);
    }

    /// The stand-in for the validator: given a `.spv` file alone, passes
    /// it where it starts with the SPIR-V magic and else says why and
    /// fails; run in the suite it does nothing.
    #[test]
    fn validator_stand_in() {
        if argument(".dxil").is_some() {
            return;
        }
        let Some(input) = argument(".spv") else {
            return;
        };
        if std::fs::read(input).unwrap().starts_with(&MAGIC) {
            std::process::exit(0);
        }
        eprintln!("\nnot SPIR-V: no magic word");
        std::process::exit(1);
    }

    /// This test binary's command line running the test `name` alone,
    /// then `rest`.
    fn this_binary(name: &str, rest: &str) -> String {
        format!(
            "\"{}\" --exact layer::tests::{name} --nocapture --test-threads=1 {rest}",
            std::env::current_exe().unwrap().display()
        )
    }

    /// A folder of its own under the system's temporary folder, emptied.
    fn scratch(name: &str) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("ravana-bench-layer-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    /// A translated compute program whose container is `container`.
    fn host_program(container: Vec<u8>) -> HostProgram {
        HostProgram {
            kind: Kind::Compute,
            finished: Finished {
                container,
                user_dwords: 0,
                samplers: 0,
                comparisons: 0,
                root_cbvs: Vec::new(),
                root_srvs: Vec::new(),
                root_uavs: Vec::new(),
                structures: Vec::new(),
                copies: Vec::new(),
                wave_size: None,
                inexact: Vec::new(),
                ordered: Vec::new(),
            },
            user_words: Vec::new(),
            sampler_words: Vec::new(),
            static_samplers: Vec::new(),
            views: Vec::new(),
            structures: Vec::new(),
            lift: None,
            listed: Vec::new(),
            list_reads: Some(Vec::new()),
            record_reads: Vec::new(),
            image_reads: Vec::new(),
            effects: None,
        }
    }

    /// A command keeps the words a pair of double quotes holds together,
    /// spaces and all, and leaves the quotes out; an empty one is refused.
    #[test]
    fn commands_split_at_spaces_outside_quotes() {
        assert_eq!(
            command(r#""C:\Program Files\tool.exe"  {in} --output={out} "" x"#).unwrap(),
            [
                r"C:\Program Files\tool.exe",
                "{in}",
                "--output={out}",
                "",
                "x"
            ]
        );
        assert!(command("   ").is_err());
    }

    /// `{in}` and `{out}` become the files' names wherever they stand, and
    /// the program's file comes last where no `{in}` stands.
    #[test]
    fn files_are_named_where_the_command_says() {
        let words = command("tool {in} -o {out} --twice={in}").unwrap();
        assert_eq!(
            filled(&words, "a.dxil", "a.spv"),
            ["tool", "a.dxil", "-o", "a.spv", "--twice=a.dxil"]
        );
        let words = command("tool --check").unwrap();
        assert_eq!(
            filled(&words, "a.dxil", "a.spv"),
            ["tool", "--check", "a.dxil"]
        );
    }

    /// The flags are read with their values, the rest taken as sources; a
    /// translator is needed, a validator needs the translator's output, and
    /// a flag without its value or a limit of no seconds is refused.
    #[test]
    fn the_command_line_is_read() {
        let args = |text: &[&str]| text.iter().map(ToString::to_string).collect::<Vec<_>>();
        let read = asked(&args(&[
            "game",
            "--translator",
            "tool {in} {out}",
            "--validator",
            "check {in}",
            "--seconds",
            "5",
            "--only",
            "AB12, cd",
            "cache",
        ]))
        .unwrap();
        assert_eq!(
            read,
            Asked {
                sources: vec![PathBuf::from("game"), PathBuf::from("cache")],
                translator: vec!["tool".into(), "{in}".into(), "{out}".into()],
                validator: Some(vec!["check".into(), "{in}".into()]),
                limit: Duration::from_secs(5),
                keep: None,
                only: vec!["ab12".into(), "cd".into()],
            }
        );
        assert!(asked(&args(&["game"])).is_err());
        assert!(
            asked(&args(&[
                "--translator",
                "tool {in}",
                "--validator",
                "check"
            ]))
            .is_err()
        );
        assert!(asked(&args(&["--translator"])).is_err());
        assert!(asked(&args(&["--translator", "tool", "--seconds", "0"])).is_err());
    }

    /// A folder gives the containers of the translations it keeps, none of
    /// its refusals, the PC containers it holds and nothing else; a
    /// built-in replacement gives its own container.
    #[test]
    fn kept_translations_and_containers_are_found() {
        let folder = scratch("found");
        let (short, stage, _, container) = replace::BUILT_IN[0];
        std::fs::write(
            folder.join("0123456789abcdef.bin"),
            cache::encode(&Ok(host_program(container.to_vec()))),
        )
        .unwrap();
        std::fs::write(
            folder.join("fedcba9876543210.bin"),
            cache::encode(&Err(String::from("refused"))),
        )
        .unwrap();
        std::fs::create_dir_all(folder.join("inner")).unwrap();
        std::fs::write(folder.join("inner").join("own.dxil"), container).unwrap();
        std::fs::write(folder.join("notes.txt"), b"nothing to check").unwrap();
        let found: Vec<Taken> = super::files(&folder)
            .unwrap()
            .iter()
            .map(|path| file_program(path))
            .collect();
        let programs: Vec<(&str, &str)> = found
            .iter()
            .filter_map(|taken| match taken {
                Taken::Program(program) => Some((program.name.as_str(), program.kind)),
                Taken::Refused | Taken::Nothing => None,
            })
            .collect();
        assert_eq!(
            programs,
            [("0123456789abcdef", "compute"), ("own", "compute")]
        );
        assert_eq!(
            found
                .iter()
                .filter(|taken| **taken == Taken::Refused)
                .count(),
            1
        );
        let options = super::lowering::card_options();
        let Taken::Program(built_in) = take(&Found::BuiltIn(&replace::BUILT_IN[0]), &options)
        else {
            panic!("a built-in replacement gives a program");
        };
        assert_eq!(built_in.name, format!("{short}.{stage}"));
        assert_eq!(built_in.container, container);
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// Each program is told as the translator and the validator take it:
    /// one written and valid passes and leaves no file behind; a failure is
    /// told with its code and what was said; one past the limit is stopped
    /// and told as timed out; one written as nothing, and one the validator
    /// refuses with what it said, are told so; the files of all but the
    /// one that passed are kept, and the report names each.
    #[test]
    fn every_outcome_is_told() {
        let folder = scratch("outcomes");
        let asked = Asked {
            sources: Vec::new(),
            translator: command(&this_binary("stand_in", "{in} {out}")).unwrap(),
            validator: Some(command(&this_binary("validator_stand_in", "{in}")).unwrap()),
            limit: Duration::from_secs(3),
            keep: Some(folder.clone()),
            only: Vec::new(),
        };
        let behaviours: [&[u8]; 5] = [b"pass", b"fail", b"hang", b"none", b"junk"];
        let found: Vec<Checked> = behaviours
            .iter()
            .map(|bytes| {
                let name = String::from_utf8(bytes.to_vec()).unwrap();
                let program = Program {
                    name,
                    kind: "compute",
                    from: String::from("a test"),
                    container: bytes.to_vec(),
                };
                super::check(&program, &asked, &folder).unwrap()
            })
            .collect();
        let outcomes: Vec<&Outcome> = found.iter().map(|checked| &checked.outcome).collect();
        assert_eq!(outcomes[0], &Outcome::Passed);
        assert!(
            matches!(outcomes[1], Outcome::Failed(said) if said.starts_with("exit 3: ") && said.ends_with("the stand-in refuses this program")),
            "{:?}",
            outcomes[1]
        );
        assert_eq!(outcomes[2], &Outcome::TimedOut);
        assert_eq!(outcomes[3], &Outcome::NoOutput);
        assert!(
            matches!(outcomes[4], Outcome::Invalid(said) if said.starts_with("exit 1: ") && said.ends_with("not SPIR-V: no magic word")),
            "{:?}",
            outcomes[4]
        );
        assert!(found[2].taken >= Duration::from_secs(3));
        assert!(!folder.join("pass.dxil").exists());
        assert!(!folder.join("pass.spv").exists());
        for kept in [
            "fail.dxil",
            "fail.txt",
            "hang.dxil",
            "none.dxil",
            "junk.spv",
        ] {
            assert!(folder.join(kept).exists(), "{kept} is kept");
        }
        let told = report(
            &Tally {
                checked: found,
                refused: 2,
            },
            &asked,
            Duration::from_secs(4),
            &folder,
        );
        assert!(told.starts_with(
            "layer check: 5 programs in 4.0 s, 1 passed, 1 failed, 1 timed out past 3 s, 1 wrote nothing, 1 invalid; 2 translations refused before"
        ));
        for line in [
            "  compute: 1 of 5 passed",
            "failed:\n  fail compute from a test: exit 3: the stand-in refuses this program",
            "timed out:\n  hang compute from a test",
            "wrote nothing:\n  none compute from a test",
            "invalid:\n  junk compute from a test: exit 1: not SPIR-V: no magic word",
        ] {
            assert!(told.contains(line), "{line} in\n{told}");
        }
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// What a command said is its first line that says error, else its
    /// last line, beside its code; a log of nothing gives the code alone.
    #[test]
    fn the_error_line_is_named() {
        let folder = scratch("said");
        let log = folder.join("log.txt");
        std::fs::write(
            &log,
            "\nerror: line 79: block 69 exits the continue, not via a structured exit\n  %69 = OpLabel\n",
        )
        .unwrap();
        assert_eq!(
            super::said(&log, Some(1)),
            "exit 1: error: line 79: block 69 exits the continue, not via a structured exit"
        );
        std::fs::write(&log, "running 1 test\nthe stand-in refuses\n\n").unwrap();
        assert_eq!(super::said(&log, Some(3)), "exit 3: the stand-in refuses");
        std::fs::write(&log, "").unwrap();
        assert_eq!(super::said(&log, Some(-1_073_741_819)), "exit 0xc0000005");
        assert_eq!(super::said(&log, None), "ended by a signal");
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// The check of many places checks a container met twice once, and
    /// stops at a command that cannot start, saying so.
    #[test]
    fn the_whole_check_takes_each_container_once() {
        let folder = scratch("whole");
        let built_in = &replace::BUILT_IN[0];
        let places = [Found::BuiltIn(built_in), Found::BuiltIn(built_in)];
        let options = super::lowering::card_options();
        let asked = |translator: &str| Asked {
            sources: Vec::new(),
            translator: command(translator).unwrap(),
            validator: None,
            limit: Duration::from_secs(30),
            keep: Some(folder.clone()),
            only: Vec::new(),
        };
        let found = check_all(
            &places,
            &asked(&this_binary("stand_in", "{in} {out}")),
            &folder,
            &options,
        )
        .unwrap();
        assert_eq!(found.checked.len(), 1);
        assert_eq!(found.checked[0].outcome, Outcome::Passed);
        assert!(
            check_all(
                &places,
                &asked("no-such-translator-anywhere {in}"),
                &folder,
                &options
            )
            .is_err()
        );
        let _ = std::fs::remove_dir_all(&folder);
    }
}
