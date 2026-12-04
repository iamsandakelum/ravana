//! `ravana-bench count <game folder> <spec cache folder> <out folder> <spec
//! log>... [--heavy <ranking>]`: DXIL instruction counts for gate M1, both
//! sides counted by one rule: the lines of a function body in the SDK
//! compiler's disassembly (`dxc -dumpbin`) that hold an instruction, that is
//! indented and not a comment. Each program goes to the compiler through a
//! scratch file deleted at once, and its disassembly is read into memory,
//! counted and dropped: for the spec build's cached programs only the count
//! and the stage its cache header gives are kept. This translator's side is
//! the archive's containers the spec build's logs name, translated as the
//! corpus translates them. The report gives the sizes of both sets, this
//! translator's 100 largest counts against the spec build's 100 largest
//! rank by rank (how many ranks are at most 5 % above, how many more than
//! 15 % above, naming ours at the first ten ranks and at each one more than
//! 15 % above), each stage's median and 90th percentile on both sides, and,
//! given the heavy ranking, where each of its programs, found by the digest
//! of its `HASH` part, falls in both stages' counts.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use anyhow::{Context, Result, bail};
use ravana_programs::archive::{self, Record};
use ravana_programs::emit::translate::translate;

use crate::join::{hash_hex, named};
use crate::lowering::card_options;

/// The game's shader archive, in its folder.
const ARCHIVE: &str = "shaders.rpf";

/// The magic of the spec build's cache files.
const MAGIC: &[u8; 4] = b"VSH1";

/// The bytes of a cache file's header before its container.
const HEADER: usize = 12;

/// The stages of the cache files, by their number there.
const STAGES: [&str; 8] = ["ls", "hs", "es", "gs", "vs", "ps", "ms", "cs"];

/// The stage of each kind of program this translator makes, as the cache
/// names it.
const KINDS: [(&str, &str); 4] = [("vs", "vs"), ("ps", "ps"), ("ms", "ms"), ("cs", "cs")];

/// Hex digits of a program as the spec build's logs name it.
const NAMED: usize = 16;

/// The ranks compared one by one.
const RANKS: usize = 100;

/// The instructions of a disassembly by the counting rule: in each function
/// body, the lines indented and not a comment.
pub(crate) fn instructions(disassembly: &str) -> u64 {
    let mut inside = false;
    let mut count = 0;
    for line in disassembly.lines() {
        if line.starts_with("define ") {
            inside = true;
        } else if inside && line.starts_with('}') {
            inside = false;
        } else if inside && line.starts_with("  ") && !line.trim_start().starts_with(';') {
            count += 1;
        }
    }
    count
}

/// The instruction count of the DXIL container `container`, handed to the
/// compiler `dxc` through the scratch file `scratch`, deleted at once; none
/// where the compiler does not read it.
fn counted(dxc: &Path, container: &[u8], scratch: &Path) -> Option<u64> {
    std::fs::write(scratch, container).ok()?;
    let output = Command::new(dxc).arg("-dumpbin").arg(scratch).output();
    let _ = std::fs::remove_file(scratch);
    let output = output.ok().filter(|output| output.status.success())?;
    Some(instructions(&String::from_utf8_lossy(&output.stdout)))
}

/// One of this translator's programs and its count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ours {
    /// The BLAKE3 of its container, as hex.
    pub(crate) blake3: String,
    /// The digest its container's `HASH` part holds, as hex.
    pub(crate) digest: String,
    /// The archive record's name.
    pub(crate) name: String,
    /// Its stage, as the cache names it.
    pub(crate) stage: &'static str,
    /// Its instructions.
    pub(crate) count: u64,
}

/// The counts of the spec build's cached programs in `folder`, by stage,
/// `workers` at a time; only the numbers are kept.
///
/// # Errors
///
/// Returns an error when the folder cannot be read.
fn spec_counts(folder: &Path, dxc: &Path, workers: usize) -> Result<Vec<(&'static str, u64)>> {
    let mut files: Vec<PathBuf> = Vec::new();
    for shelf in
        std::fs::read_dir(folder).with_context(|| format!("reading {}", folder.display()))?
    {
        let Ok(entries) = std::fs::read_dir(shelf?.path()) else {
            continue;
        };
        files.extend(entries.flatten().map(|entry| entry.path()));
    }
    let next = AtomicUsize::new(0);
    let found = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for worker in 0..workers {
            let (files, next, found) = (&files, &next, &found);
            scope.spawn(move || {
                let scratch = scratch_file("spec", worker);
                while let Some(file) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let Ok(bytes) = std::fs::read(file) else {
                        continue;
                    };
                    if bytes.get(..4) != Some(&MAGIC[..]) {
                        continue;
                    }
                    let stage = bytes
                        .get(4..8)
                        .map(|word| u32::from_le_bytes([word[0], word[1], word[2], word[3]]))
                        .and_then(|stage| usize::try_from(stage).ok())
                        .and_then(|stage| STAGES.get(stage).copied());
                    let (Some(stage), Some(container)) = (stage, bytes.get(HEADER..)) else {
                        continue;
                    };
                    if let Some(count) = counted(dxc, container, &scratch) {
                        found
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .push((stage, count));
                    }
                }
            });
        }
    });
    Ok(found.into_inner().unwrap_or_else(PoisonError::into_inner))
}

/// A scratch file of this process for `side`'s `worker`.
fn scratch_file(side: &str, worker: usize) -> PathBuf {
    std::env::temp_dir().join(format!(
        "ravana-count-{}-{side}-{worker}.dxil",
        std::process::id()
    ))
}

/// The counts of this translator's programs for the containers of `records`
/// whose BLAKE3 the spec build's logs name in `wanted`, `workers` at a time,
/// with how many of the named containers the archive holds.
fn our_counts(
    records: &[Record<'_>],
    wanted: &BTreeSet<String>,
    dxc: &Path,
    workers: usize,
) -> (Vec<Ours>, usize) {
    let next = AtomicUsize::new(0);
    let found: Mutex<BTreeMap<String, Ours>> = Mutex::new(BTreeMap::new());
    let held: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    let options = card_options();
    std::thread::scope(|scope| {
        for worker in 0..workers {
            let (next, found, held, options) = (&next, &found, &held, &options);
            scope.spawn(move || {
                let scratch = scratch_file("ours", worker);
                while let Some(record) = records.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let Ok(container) = record.unpack() else {
                        continue;
                    };
                    let blake3 = blake3::hash(&container).to_hex().to_string();
                    let Some(logged) = blake3.get(..NAMED).filter(|hex| wanted.contains(*hex))
                    else {
                        continue;
                    };
                    if !held
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .insert(logged.to_owned())
                    {
                        continue;
                    }
                    let Ok(Ok(program)) =
                        std::panic::catch_unwind(|| translate(&container, options))
                    else {
                        continue;
                    };
                    let Some(stage) = KINDS
                        .iter()
                        .find(|(kind, _)| *kind == program.kind.model_name())
                        .map(|&(_, stage)| stage)
                    else {
                        continue;
                    };
                    let Some(count) = counted(dxc, &program.finished.container, &scratch) else {
                        continue;
                    };
                    let digest = hash_hex(&container);
                    let name = record.name.map_or_else(
                        || format!("record at {:#x}", record.offset),
                        ToOwned::to_owned,
                    );
                    found.lock().unwrap_or_else(PoisonError::into_inner).insert(
                        blake3.clone(),
                        Ours {
                            blake3,
                            digest,
                            name,
                            stage,
                            count,
                        },
                    );
                }
            });
        }
    });
    let held = held
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner)
        .len();
    let ours = found
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner)
        .into_values()
        .collect();
    (ours, held)
}

/// The value at `share` percent of `values`, sorted, by the rank below.
fn percentile(values: &[u64], share: usize) -> u64 {
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    match sorted.len() {
        0 => 0,
        count => sorted.get((count - 1) * share / 100).copied().unwrap_or(0),
    }
}

/// `value` over `base`, less one, in percent; 0 where `base` is 0.
#[expect(
    clippy::cast_precision_loss,
    reason = "instruction counts are far below 2^52"
)]
fn above(value: u64, base: u64) -> f64 {
    if base == 0 {
        return 0.0;
    }
    (value as f64 / base as f64 - 1.0) * 100.0
}

/// The share of `values` at or below `value`, in percent.
#[expect(
    clippy::cast_precision_loss,
    reason = "counts of programs are far below 2^52"
)]
fn placed(values: &[u64], value: u64) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.iter().filter(|&&other| other <= value).count() as f64 / values.len() as f64 * 100.0
}

/// How many programs the spec build's logs name, and how many of them the
/// game's archive holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Named {
    /// The programs the logs name.
    pub(crate) logged: usize,
    /// Those the archive holds.
    pub(crate) held: usize,
}

/// The report of `ours` against `spec`, of the programs `named` says, the
/// programs of `heavy` (the heavy ranking's digests in its order, with
/// their names) placed in both.
pub(crate) fn report(
    ours: &[Ours],
    spec: &[(&'static str, u64)],
    named: Named,
    heavy: &[(String, String)],
) -> String {
    let mut out = String::from(
        "counting rule: the lines of a function body in dxc -dumpbin's disassembly that hold an instruction (indented, not a comment)\n",
    );
    let _ = writeln!(
        out,
        "the spec logs name {} programs, the archive holds {} of them, this translator translated {}; the spec cache's programs counted: {}",
        named.logged,
        named.held,
        ours.len(),
        spec.len()
    );
    let mut our_sorted: Vec<&Ours> = ours.iter().collect();
    let mut spec_sorted: Vec<u64> = spec.iter().map(|&(_, count)| count).collect();
    our_sorted.sort_by(|first, second| {
        second
            .count
            .cmp(&first.count)
            .then_with(|| first.name.cmp(&second.name))
    });
    spec_sorted.sort_unstable_by(|first, second| second.cmp(first));
    let ranks = our_sorted.len().min(spec_sorted.len()).min(RANKS);
    let differences: Vec<f64> = (0..ranks)
        .map(|rank| above(our_sorted[rank].count, spec_sorted[rank]))
        .collect();
    let within = differences
        .iter()
        .filter(|&&difference| difference <= 5.0)
        .count();
    let beyond = differences
        .iter()
        .filter(|&&difference| difference > 15.0)
        .count();
    let _ = writeln!(
        out,
        "largest {ranks} rank by rank: ours at most 5 % above the spec build's at {within}, more than 15 % above at {beyond} (gate: 95 and 0)"
    );
    for (rank, difference) in differences.iter().enumerate() {
        if rank < 10 || *difference > 15.0 {
            let _ = writeln!(
                out,
                "  rank {:>3}: ours {:>7}, spec {:>7}, {:+.1} %; ours there: {} {}",
                rank + 1,
                our_sorted[rank].count,
                spec_sorted[rank],
                difference,
                our_sorted[rank].stage,
                our_sorted[rank].name
            );
        }
    }
    stages(&mut out, ours, spec);
    placements(&mut out, ours, spec, heavy);
    out
}

/// Adds to `out` each stage's median and 90th percentile of `ours` and
/// `spec`, and how far ours stand above the spec build's.
fn stages(out: &mut String, ours: &[Ours], spec: &[(&'static str, u64)]) {
    for stage in ["vs", "ps", "ms", "cs"] {
        let our_stage: Vec<u64> = ours
            .iter()
            .filter(|program| program.stage == stage)
            .map(|program| program.count)
            .collect();
        let spec_stage: Vec<u64> = spec
            .iter()
            .filter(|(of, _)| *of == stage)
            .map(|&(_, count)| count)
            .collect();
        let (our_median, our_p90) = (percentile(&our_stage, 50), percentile(&our_stage, 90));
        let (spec_median, spec_p90) = (percentile(&spec_stage, 50), percentile(&spec_stage, 90));
        let _ = writeln!(
            *out,
            "{stage}: ours {} programs, median {our_median} ({:+.1} %), p90 {our_p90} ({:+.1} %); spec {} programs, median {spec_median}, p90 {spec_p90} (gate: at most +5 %)",
            our_stage.len(),
            above(our_median, spec_median),
            above(our_p90, spec_p90),
            spec_stage.len()
        );
    }
}

/// Adds to `out` where each program of `heavy` (digests and names in the
/// heavy ranking's order) falls in its stage's counts of `ours` and `spec`.
fn placements(
    out: &mut String,
    ours: &[Ours],
    spec: &[(&'static str, u64)],
    heavy: &[(String, String)],
) {
    if !heavy.is_empty() {
        let _ = writeln!(
            *out,
            "the heavy programs placed (share of the stage's counts at or below theirs):"
        );
        for (rank, (digest, name)) in heavy.iter().enumerate() {
            match ours.iter().find(|program| program.digest == *digest) {
                Some(program) => {
                    let our_stage: Vec<u64> = ours
                        .iter()
                        .filter(|other| other.stage == program.stage)
                        .map(|other| other.count)
                        .collect();
                    let spec_stage: Vec<u64> = spec
                        .iter()
                        .filter(|(of, _)| *of == program.stage)
                        .map(|&(_, count)| count)
                        .collect();
                    let _ = writeln!(
                        *out,
                        "  {:>3} {} {}: {} instructions, at {:.0} % of ours and {:.0} % of the spec build's {} counts",
                        rank + 1,
                        program.stage,
                        name,
                        program.count,
                        placed(&our_stage, program.count),
                        placed(&spec_stage, program.count),
                        program.stage
                    );
                }
                None => {
                    let _ = writeln!(
                        *out,
                        "  {:>3} {digest} {name}: not translated here, or not named by the spec logs",
                        rank + 1
                    );
                }
            }
        }
    }
}

/// The digests and names of the heavy ranking `text`, in its order: each
/// line after the first `rank share % time ms digest name`.
fn heavy_ranking(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let words: Vec<&str> = line.split_whitespace().collect();
            match words.as_slice() {
                [rank, _, "%", _, "ms", digest, name @ ..] if rank.parse::<u32>().is_ok() => {
                    Some(((*digest).to_owned(), name.join(" ")))
                }
                _ => None,
            }
        })
        .collect()
}

/// Runs `ravana-bench count` with the arguments after its name.
///
/// # Errors
///
/// Returns an error for arguments it does not take, a compiler it cannot
/// find, or a folder or file it cannot read or write.
pub(crate) fn run(args: &[String]) -> Result<()> {
    let usage = "ravana-bench count <game folder> <spec cache folder> <out folder> <spec log>... [--heavy <ranking>]";
    let (mut rest, heavy_file) = match args.iter().position(|arg| arg == "--heavy") {
        Some(at) => (args[..at].to_vec(), args.get(at + 1).cloned()),
        None => (args.to_vec(), None),
    };
    if rest.len() < 4 {
        bail!("usage: {usage}");
    }
    let logs = rest.split_off(3);
    let [game, cache, out] = rest.as_slice() else {
        bail!("usage: {usage}");
    };
    let dxc = ravana_d3d::pc_compiler()
        .context("no dxc.exe: install the Windows SDK or set RAVANA_PC_DXC")?;
    let mut wanted = BTreeSet::new();
    for log in &logs {
        wanted.extend(named(
            &std::fs::read_to_string(log).with_context(|| format!("reading {log}"))?,
        ));
    }
    let workers = std::thread::available_parallelism().map_or(4, usize::from);
    let spec = spec_counts(Path::new(cache), &dxc, workers)?;
    let path = Path::new(game).join(ARCHIVE);
    let data = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
    let records: Vec<Record<'_>> = archive::records(&data).collect();
    let (ours, held) = our_counts(&records, &wanted, &dxc, workers);
    let named = Named {
        logged: wanted.len(),
        held,
    };
    let heavy = match &heavy_file {
        Some(file) => heavy_ranking(
            &std::fs::read_to_string(file).with_context(|| format!("reading {file}"))?,
        ),
        None => Vec::new(),
    };
    let out = Path::new(out);
    std::fs::create_dir_all(out).with_context(|| format!("making {}", out.display()))?;
    let mut table = String::from("blake3,digest,name,stage,instructions\n");
    for program in &ours {
        let _ = writeln!(
            table,
            "{},{},{},{},{}",
            program.blake3,
            program.digest,
            program.name.replace(',', ";"),
            program.stage,
            program.count
        );
    }
    std::fs::write(out.join("ours.csv"), table)?;
    let spec_table = spec.iter().fold(
        String::from("stage,instructions\n"),
        |mut text, (stage, count)| {
            let _ = writeln!(text, "{stage},{count}");
            text
        },
    );
    std::fs::write(out.join("spec.csv"), spec_table)?;
    let text = report(&ours, &spec, named, &heavy);
    std::fs::write(out.join("report.txt"), &text)?;
    print!("{text}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Named, Ours, heavy_ranking, instructions, report};

    /// A program of `stage` with `count` instructions and the digest `digest`.
    fn ours(stage: &'static str, count: u64, digest: &str) -> Ours {
        Ours {
            blake3: String::from("b3"),
            digest: digest.to_owned(),
            name: String::from("P"),
            stage,
            count,
        }
    }

    /// The rule counts the indented lines of function bodies that are no
    /// comment, and nothing outside the bodies; the report gives the sets'
    /// sizes, compares the largest counts rank by rank, naming ours at each
    /// rank shown, compares each stage's median and 90th percentile, and
    /// places the heavy programs by their digest.
    #[test]
    fn counts_and_compares() {
        let disassembly = "; a comment\ndefine void @main() {\n  %1 = add i32 0, 1\n  ; inside, a comment\n  call void @x()\n\n; <label>:2\n  ret void\n}\n  outside\n";
        assert_eq!(instructions(disassembly), 3);
        let ranking = heavy_ranking(
            "the card's time per frame over 9 seconds: median 1.00 ms, p90 2.00 ms\n  1   12.5 %    3.000 ms  0a0b  PS_Rock\n",
        );
        assert_eq!(
            ranking,
            vec![(String::from("0a0b"), String::from("PS_Rock"))]
        );
        let programs = [
            ours("ps", 110, "0a0b"),
            ours("ps", 50, "cccc"),
            ours("cs", 300, "dddd"),
        ];
        let spec = [("ps", 100), ("ps", 60), ("cs", 280)];
        let named = Named { logged: 4, held: 3 };
        let text = report(&programs, &spec, named, &ranking);
        assert!(text.contains("the spec logs name 4 programs, the archive holds 3 of them, this translator translated 3; the spec cache's programs counted: 3"));
        assert!(text.contains("largest 3 rank by rank: ours at most 5 % above the spec build's at 1, more than 15 % above at 0"));
        assert!(text.contains("rank   1: ours     300, spec     280, +7.1 %; ours there: cs P"));
        assert!(text.contains("ps: ours 2 programs, median 50 (-16.7 %), p90 50 (-16.7 %); spec 2 programs, median 60, p90 60"));
        assert!(text.contains("1 ps PS_Rock: 110 instructions, at 100 % of ours and 100 % of the spec build's ps counts"));
    }
}
