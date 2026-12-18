//! `ravana-bench stacks <log> --pdb <file> [--threads <names>] [--all]`:
//! the thread stacks a run's log gave, `RAVANA_STALL_STACKS`'s and
//! `RAVANA_STACKS`'s, the runtime library's frames named from its PDB,
//! loaded alone, so neither the library nor the program it was built into
//! is needed. Each frame of the library is told with the functions inlined
//! there before the one holding it, innermost first, each with its file
//! and line; every frame but a stack's first is a return address, named at
//! the call before it. Only stacks holding a frame of the library are
//! told, unless `--all`; with `--threads`, only the threads whose names
//! hold one of the names given apart by commas. The PDB must be the one of
//! the build the run used: nothing here can tell, but the names making
//! sense, each of Ravana's threads starting in the standard library's
//! `thread_start`.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use ravana_sys::samples::names::{Frame, Names, Source};

/// The runtime library's file name, as stack lines name its frames.
const LIBRARY: &str = "ravana_runtime.dll";

/// Where the PDB's module is loaded in the session: a made-up base, as
/// only offsets in it are named.
const BASE: u64 = 0x1_0000_0000;

/// The bytes the PDB's module is taken to span, past any library's size.
const SPAN: u32 = 1 << 30;

/// The usage line.
const USAGE: &str = "usage: ravana-bench stacks <log> --pdb <file> [--threads <names>] [--all]";

/// What the command line asks for.
#[derive(Debug, Default, PartialEq, Eq)]
struct Asked {
    /// The log.
    log: PathBuf,
    /// The runtime library's PDB.
    pdb: PathBuf,
    /// Parts of the names of the threads told; every thread with none.
    threads: Vec<String>,
    /// Whether stacks with no frame of the library are told too.
    all: bool,
}

/// One thread's stack as a log line gives it.
#[derive(Debug, PartialEq, Eq)]
struct Stack<'a> {
    /// What the line says before the frames: the thread's id, name, start,
    /// priorities and processors.
    head: &'a str,
    /// The thread's name.
    name: &'a str,
    /// The frames, innermost first, each `module+0x1a2b` or an address.
    frames: Vec<&'a str>,
}

/// Tells the stacks of the log the command line names.
///
/// # Errors
///
/// A message where the arguments, the log or the PDB will not do.
pub(crate) fn run(args: &[String]) -> Result<()> {
    let asked = asked(args)?;
    let text = std::fs::read_to_string(&asked.log)
        .with_context(|| format!("reading {}", asked.log.display()))?;
    let folders: Vec<PathBuf> = asked.pdb.parent().map(PathBuf::from).into_iter().collect();
    let mut names =
        Names::open_for_lines(&folders).context("the debug help library could not be loaded")?;
    match names.load(&asked.pdb, BASE, SPAN) {
        Source::Pdb(pdb) => println!("{LIBRARY} named from {}", pdb.display()),
        Source::Exports | Source::Nothing => {
            bail!("{} could not be read as a PDB", asked.pdb.display())
        }
    }
    let mut told = 0_usize;
    for stack in text.lines().filter_map(stack) {
        let wanted = asked.threads.is_empty()
            || asked
                .threads
                .iter()
                .any(|part| stack.name.contains(part.as_str()));
        let ours = stack.frames.iter().any(|frame| offset(frame).is_some());
        if !wanted || !(ours || asked.all) {
            continue;
        }
        tell(&stack, &mut names);
        told += 1;
    }
    println!("\n{told} stacks told");
    Ok(())
}

/// What `args` ask for.
///
/// # Errors
///
/// A message where no log or no PDB is named or a flag lacks its value.
fn asked(args: &[String]) -> Result<Asked> {
    let mut asked = Asked::default();
    let mut log = None;
    let mut pdb = None;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--pdb" => pdb = Some(PathBuf::from(rest.next().context("--pdb needs a file")?)),
            "--threads" => {
                asked.threads = rest
                    .next()
                    .context("--threads needs names")?
                    .split(',')
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned)
                    .collect();
            }
            "--all" => asked.all = true,
            _ => log = Some(PathBuf::from(arg)),
        }
    }
    let (Some(log), Some(pdb)) = (log, pdb) else {
        bail!(USAGE);
    };
    asked.log = log;
    asked.pdb = pdb;
    Ok(asked)
}

/// The stack `line` gives, where it is a thread's stack line:
/// `thread <id> '<name>' from <start>, priority ...: <frame> < <frame> ...`.
fn stack(line: &str) -> Option<Stack<'_>> {
    let at = line.find("thread ")?;
    let line = &line[at..];
    let (head, frames) = line.split_once(": ")?;
    let quoted = head.split_once('\'')?.1;
    let (name, after) = quoted.split_once('\'')?;
    if !after.starts_with(" from ") {
        return None;
    }
    let frames = frames
        .split(" < ")
        .map(str::trim)
        .filter(|frame| !frame.is_empty())
        .collect();
    Some(Stack { head, name, frames })
}

/// The offset of `frame` in the runtime library, where it names one.
fn offset(frame: &str) -> Option<u64> {
    let (module, offset) = frame.split_once('+')?;
    if !module.eq_ignore_ascii_case(LIBRARY) {
        return None;
    }
    u64::from_str_radix(offset.strip_prefix("0x")?, 16).ok()
}

/// Prints `stack`, its frames of the library named by `names`.
fn tell(stack: &Stack<'_>, names: &mut Names) {
    println!("\n{}", stack.head);
    for (place, frame) in stack.frames.iter().enumerate() {
        let Some(offset) = offset(frame) else {
            println!("  {frame}");
            continue;
        };
        let called = u64::from(place > 0);
        let functions = names.frames(BASE + offset - called);
        if functions.is_empty() {
            println!("  {frame}");
            continue;
        }
        for (step, function) in functions.iter().enumerate() {
            let shown = if step == 0 { *frame } else { "" };
            println!("  {shown:<28} {}", told(function));
        }
    }
}

/// One function of a frame as told: inlined ones marked, its file
/// shortened to the part from the workspace's or the standard library's
/// folder on, and its line.
fn told(function: &Frame) -> String {
    let mark = if function.inlined { "(inlined) " } else { "" };
    let place = function.file.as_deref().map_or_else(String::new, |file| {
        format!("  {}:{}", short(file), function.line)
    });
    format!("{mark}{}{place}", function.name)
}

/// `file` from its `crates`, `apps`, `library` or `src` folder on, with
/// forward slashes; whole where it has none of them.
fn short(file: &str) -> String {
    let file = file.replace('\\', "/");
    ["/crates/", "/apps/", "/library/", "/src/"]
        .iter()
        .find_map(|folder| file.find(folder).map(|at| file[at + 1..].to_owned()))
        .unwrap_or(file)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{Asked, asked, offset, short, stack};

    /// A stall stack line gives its thread's head, name and frames,
    /// innermost first; other lines give none.
    #[test]
    fn reads_stack_lines() {
        let line = "   68.724  INFO   stacks     thread 27272 'ravana sender' from ravana_runtime.dll+0xb39430, priority 11 (base 1), processors 0xffffffff: ntdll.dll+0x16a064 < ravana_runtime.dll+0x27b239 < KERNEL32.DLL+0x2dda7";
        let read = stack(line).unwrap();
        assert_eq!(read.name, "ravana sender");
        assert!(read.head.starts_with("thread 27272 'ravana sender' from "));
        assert_eq!(
            read.frames,
            [
                "ntdll.dll+0x16a064",
                "ravana_runtime.dll+0x27b239",
                "KERNEL32.DLL+0x2dda7"
            ]
        );
        assert_eq!(
            stack("   68.723  INFO   stacks     every other thread's stack  threads=195"),
            None
        );
        let unnamed = stack("thread 6052 '' from game.exe+0x10, priority 15 (base 16), processors 0x1: ntdll.dll+0x1").unwrap();
        assert_eq!(unnamed.name, "");
        assert_eq!(unnamed.frames, ["ntdll.dll+0x1"]);
    }

    /// Only the runtime library's frames give an offset.
    #[test]
    fn names_only_the_runtime_library() {
        assert_eq!(offset("ravana_runtime.dll+0x27b239"), Some(0x27_b239));
        assert_eq!(offset("RAVANA_RUNTIME.DLL+0x10"), Some(0x10));
        assert_eq!(offset("ntdll.dll+0x16a064"), None);
        assert_eq!(offset("0x7ff8004a0000"), None);
        assert_eq!(offset("ravana_runtime.dll+zz"), None);
    }

    /// The flags and the log are read in any order; a log and a PDB are
    /// both needed.
    #[test]
    fn reads_its_arguments() {
        let args: Vec<String> = [
            "--pdb",
            "r.pdb",
            "run.log",
            "--threads",
            "send,line",
            "--all",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(
            asked(&args).unwrap(),
            Asked {
                log: PathBuf::from("run.log"),
                pdb: PathBuf::from("r.pdb"),
                threads: vec![String::from("send"), String::from("line")],
                all: true,
            }
        );
        assert!(asked(&[String::from("run.log")]).is_err());
        assert!(asked(&[String::from("--pdb"), String::from("r.pdb")]).is_err());
    }

    /// Files are told from the workspace's or the standard library's
    /// folder on.
    #[test]
    fn shortens_files() {
        assert_eq!(
            short(r"\checkout\crates\ravana-graphics\src\host.rs"),
            "crates/ravana-graphics/src/host.rs"
        );
        assert_eq!(
            short(r"\rustc\abc\library\std\src\thread\mod.rs"),
            "library/std/src/thread/mod.rs"
        );
        assert_eq!(short("plain.rs"), "plain.rs");
    }
}
