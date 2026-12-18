//! `ravana-bench play-samples <file> [--pdb <file or folder>] [--image
//! <library>] [--most <n>] [--focus <names>] [--callers <names>]`: a run's
//! play samples, the tally `RAVANA_PLAY_SAMPLES=1` wrote to
//! `play-samples-<process>.tsv` in the logs folder, told by class as the
//! run's log tells them, with longer ranks and whole names. The profiled
//! image's functions the run could not name, and all of them with
//! `--pdb`, are named here from the image's PDB, looked for in the folder
//! `--pdb` names, or that of the file it names, and beside the image: the
//! runtime library the run wrote into the cache, unless `--image` names a
//! copy of it; the PDB is taken only where it matches the image. With
//! `--focus`, for each function whose name ends with one of the names
//! given apart by commas, the functions it called in the busy samples of
//! the stacks kept that hold it, `(self)` where it stood in itself; with
//! `--callers`, the functions that called it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use ravana_sys::samples::names::{Named, Names, Source};
use ravana_sys::samples::tally::{Ranked, State, Tally, Written, percent};

/// The functions each rank tells unless `--most` says.
const MOST: usize = 40;

/// What the command line asks for.
#[derive(Debug, Default)]
struct Asked {
    /// The tally.
    file: PathBuf,
    /// The PDB, or its folder.
    pdb: Option<PathBuf>,
    /// The image the PDB belongs to, where not the one the tally names.
    image: Option<PathBuf>,
    /// The functions each rank tells.
    most: usize,
    /// The ends of the names whose callees are told.
    focus: Vec<String>,
    /// The ends of the names whose callers are told.
    callers: Vec<String>,
}

/// `count` as a float, for averages.
#[expect(
    clippy::cast_precision_loss,
    reason = "a run's samples and ticks stay far below 2^52"
)]
const fn real(count: u64) -> f64 {
    count as f64
}

/// Tells the tally the command line names.
///
/// # Errors
///
/// A message where the arguments, the tally, the image or its PDB will
/// not do.
pub(crate) fn run(args: &[String]) -> Result<()> {
    let asked = asked(args)?;
    let text = std::fs::read_to_string(&asked.file)
        .with_context(|| format!("reading {}", asked.file.display()))?;
    let mut written = Tally::read(&text)
        .map_err(anyhow::Error::msg)
        .with_context(|| format!("reading {}", asked.file.display()))?;
    rename(&mut written, &asked)?;
    tell(&written, &asked);
    Ok(())
}

/// What `args` ask for.
///
/// # Errors
///
/// A message where no tally is named or a flag lacks its value.
fn asked(args: &[String]) -> Result<Asked> {
    let mut asked = Asked {
        most: MOST,
        ..Asked::default()
    };
    let mut file = None;
    let mut rest = args.iter();
    let list = |text: &str| -> Vec<String> {
        text.split(',')
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect()
    };
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--pdb" => asked.pdb = Some(PathBuf::from(rest.next().context("--pdb needs a path")?)),
            "--image" => {
                asked.image = Some(PathBuf::from(rest.next().context("--image needs a path")?));
            }
            "--most" => asked.most = rest.next().context("--most needs a count")?.parse()?,
            "--focus" => asked.focus = list(rest.next().context("--focus needs names")?),
            "--callers" => asked.callers = list(rest.next().context("--callers needs names")?),
            _ => file = Some(PathBuf::from(arg)),
        }
    }
    let Some(file) = file else {
        bail!(
            "usage: ravana-bench play-samples <file> [--pdb <file or folder>] [--image <library>] [--most <n>] [--focus <names>] [--callers <names>]"
        );
    };
    asked.file = file;
    Ok(asked)
}

/// Names the profiled image's functions in `written` from its PDB, where
/// `asked` names one or the run left some unnamed.
///
/// # Errors
///
/// A message where the image is not there or no PDB matching it is found.
fn rename(written: &mut Written, asked: &Asked) -> Result<()> {
    let header = &written.header;
    let module = header.image.file_name();
    let unnamed = written
        .functions
        .iter()
        .any(|function| function.module == module && !function.known);
    if asked.pdb.is_none() && !unnamed {
        return Ok(());
    }
    let image = asked
        .image
        .clone()
        .unwrap_or_else(|| header.image.path.clone());
    if !image.is_file() {
        bail!(
            "{} is not there: name the runtime library the run used with --image",
            image.display()
        );
    }
    let mut folders: Vec<PathBuf> = Vec::new();
    if let Some(pdb) = &asked.pdb {
        folders.push(if pdb.is_file() {
            pdb.parent().map_or_else(PathBuf::new, Path::to_path_buf)
        } else {
            pdb.clone()
        });
    }
    folders.extend(image.parent().map(Path::to_path_buf));
    let mut names = Names::open(&folders).context("the debug help library could not be loaded")?;
    let size = u32::try_from(header.image.end.saturating_sub(header.image.base)).unwrap_or(0);
    let base = header.image.base;
    match names.load(&image, base, size) {
        Source::Pdb(pdb) => println!("{module} named from {}", pdb.display()),
        Source::Exports | Source::Nothing => {
            let looked: Vec<String> = folders
                .iter()
                .map(|folder| folder.display().to_string())
                .collect();
            bail!(
                "no PDB matching {} was found in {}",
                image.display(),
                looked.join(", ")
            );
        }
    }
    for function in written
        .functions
        .iter_mut()
        .filter(|function| function.module == module)
    {
        if let Some(found) = names.function(base + function.offset) {
            function.name = found.name;
            function.known = true;
        }
    }
    Ok(())
}

/// Prints `written`'s classes, as `asked` asks.
fn tell(written: &Written, asked: &Asked) {
    let header = &written.header;
    let ticks = header.ticks.max(1);
    println!(
        "{}: {:.0} seconds, {} ticks, {:.0} a second; {} at {:#x}; stacks not kept {}",
        asked.file.display(),
        header.seconds,
        header.ticks,
        real(header.ticks) / header.seconds.max(0.001),
        header.image.path.display(),
        header.image.base,
        written.tally.left_out()
    );
    let functions = &written.functions;
    let name = |number: u64| {
        usize::try_from(number)
            .ok()
            .and_then(|at| functions.get(at))
            .cloned()
            .unwrap_or_else(|| Named {
                name: String::from("?"),
                module: String::from("?"),
                offset: 0,
                known: false,
            })
    };
    let reports = written
        .tally
        .reports(asked.most, &mut |number, _| name(number));
    for report in &reports {
        let counts = report.counts;
        let class = header.classes.get(report.class).map_or("?", String::as_str);
        println!(
            "\n{class}: {} samples, {}% busy, {}% waiting, {} missed, {:.2} threads busy at once, {:.1} us stopped a sample",
            counts.walked,
            percent(counts.busy(), counts.walked),
            percent(counts.waiting, counts.walked),
            counts.missed,
            real(counts.busy_weight) / 1000.0 / real(ticks),
            real(counts.stopped) / real(counts.walked.max(1)) / 1000.0
        );
        print_rank(
            "modules the busy samples stood in",
            &report.modules,
            counts.busy(),
        );
        print_rank(
            "functions the busy samples stood in",
            &report.innermost,
            counts.busy(),
        );
        print_rank(
            &format!(
                "functions on the busy samples' stacks, {} on nearly every one left out",
                report.on_every_stack
            ),
            &report.anywhere,
            counts.busy(),
        );
        print_rank(
            "functions on the waiting samples' stacks",
            &report.waits,
            counts.waiting,
        );
        for (wanted, callers) in asked
            .focus
            .iter()
            .map(|wanted| (wanted, false))
            .chain(asked.callers.iter().map(|wanted| (wanted, true)))
        {
            let (within, by) =
                neighbours(&written.tally, functions, (report.class, wanted), callers);
            let told = if callers { "callers" } else { "callees" };
            print_rank(
                &format!("{told} of {wanted} in {within} busy samples of the stacks kept"),
                &by,
                within,
            );
        }
    }
}

/// Prints `ranked` under `title`, each with its share of `of` samples.
fn print_rank(title: &str, ranked: &[Ranked], of: u64) {
    println!("  {title}:");
    for ranked in ranked {
        println!(
            "  {:>6}% {:>9} {}",
            percent(ranked.count, of),
            ranked.count,
            ranked.name
        );
    }
}

/// The busy samples of the stacks `tally` kept for class `class` that
/// hold a function whose name, by `functions`, ends with `wanted`, and how
/// many of them each function held beside it: the one it called, `(self)`
/// where it stood in itself; with `callers` the one that called it.
fn neighbours(
    tally: &Tally,
    functions: &[Named],
    (class, wanted): (usize, &str),
    callers: bool,
) -> (u64, Vec<Ranked>) {
    let name_of = |number: u32| {
        usize::try_from(number)
            .ok()
            .and_then(|at| functions.get(at))
            .map_or("?", |function| function.name.as_str())
    };
    let mut by: HashMap<&str, u64> = HashMap::new();
    let mut within = 0_u64;
    for (kept, state, stack, count) in tally.stacks() {
        if kept != class || state != State::Busy {
            continue;
        }
        let holds = |at: &usize| name_of(stack[*at]).ends_with(wanted);
        let found = if callers {
            (0..stack.len()).find(holds)
        } else {
            (0..stack.len()).rev().find(holds)
        };
        let Some(at) = found else {
            continue;
        };
        within += count;
        let beside = if callers {
            stack.get(at + 1).map_or("?", |&number| name_of(number))
        } else {
            at.checked_sub(1)
                .map_or("(self)", |inner| name_of(stack[inner]))
        };
        *by.entry(beside).or_default() += count;
    }
    let mut ranked: Vec<Ranked> = by
        .into_iter()
        .map(|(name, count)| Ranked {
            name: name.to_owned(),
            count,
        })
        .collect();
    ranked.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(&b.name)));
    (within, ranked)
}

#[cfg(test)]
mod tests {
    use ravana_sys::samples::names::Named;
    use ravana_sys::samples::tally::Tally;

    use super::{asked, neighbours};

    /// The flags and the file are read in any order, names apart by
    /// commas; no file is refused.
    #[test]
    fn reads_its_arguments() {
        let args: Vec<String> = ["--most", "7", "t.tsv", "--focus", "a,b", "--pdb", "p"]
            .map(String::from)
            .to_vec();
        let read = asked(&args).unwrap();
        assert_eq!(read.file, std::path::PathBuf::from("t.tsv"));
        assert_eq!(read.most, 7);
        assert_eq!(read.focus, ["a", "b"]);
        assert_eq!(read.pdb, Some(std::path::PathBuf::from("p")));
        assert_eq!(read.callers.len(), 0);
        assert!(asked(&[String::from("--most"), String::from("3")]).is_err());
    }

    /// The callees of a function are the functions inside it on the busy
    /// stacks kept, `(self)` where it stood in itself; its callers those
    /// outside it.
    #[test]
    fn tells_callees_and_callers() {
        let text = "ravana-samples\t1\nclasses\tlist\ntime\t1.000\t1000\nimage\tr.dll\tC:\\r.dll\t0x1000\t0x2000\t-\nclass\t0\t6\t1\t0\t6000\t5000\t0\nfunction\t0\t0\tr.dll\t0x10\tinner\t1\nfunction\t1\t0\tr.dll\t0x20\tlist_words\t1\nfunction\t2\t0\tr.dll\t0x30\tserve\t1\nstack\t0\tbusy\t3\t0,1,2\nstack\t0\tbusy\t2\t1,2\nstack\t0\twaiting\t1\t1,2\nleft_out\t0\n";
        let written = Tally::read(text).unwrap();
        let functions: Vec<Named> = written.functions.clone();
        let (within, callees) = neighbours(&written.tally, &functions, (0, "list_words"), false);
        assert_eq!(within, 5);
        let callees: Vec<(&str, u64)> = callees
            .iter()
            .map(|ranked| (ranked.name.as_str(), ranked.count))
            .collect();
        assert_eq!(callees, [("inner", 3), ("(self)", 2)]);
        let (within, outside) = neighbours(&written.tally, &functions, (0, "words"), true);
        assert_eq!(within, 5);
        assert_eq!(outside[0].name, "serve");
        assert_eq!(outside[0].count, 5);
    }
}
