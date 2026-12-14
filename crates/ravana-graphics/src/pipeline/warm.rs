//! The child side of `ravana warm`, spec 09 3.17: a process the launcher
//! starts as the prepared game image with `RAVANA_WARM` set builds
//! pipelines of the book of created pipelines on the host device, one
//! after another and without the title, and tells the launcher of each on
//! standard output, so the driver keeps what it builds under the game's own
//! program. The pipeline library is left alone, what is made kept by the
//! driver's own cache, unless `RAVANA_WARM_LIBRARY=1` asks the process to
//! keep what it makes in the library and save it at the end, which one
//! process at a time does. The request is `keys`, `hosts:` and the numbers
//! to tell the host pipelines' own hashes of without making them,
//! `<first>+<count>`, or numbers of the book's pipelines listed with
//! commas; put after the name of a book the game's files give and a colon,
//! `shipped:` or `pack:`, it is of that book instead, in its folder under
//! the book's own. `ship` writes the book of the compute pipelines the game
//! ships, [`super::shipped`], of the archive in `RAVANA_GAME_DIR` and of
//! this process's image and the game's libraries beside it; `pack` the
//! book of the graphics pipelines of its pipeline pack, [`super::pack`].
//! `library` makes, on every core and through the pipeline library, every
//! pipeline the list [`KEEP_LIST`] in the pipelines folder names, so the
//! library keeps each, and saves it once at the end: the warm's builds
//! before it leave each in the driver's own cache, so making it again
//! takes little. `library again` makes the library again from the list
//! alone, as a warm does once the library passes its cap: the kept library
//! only lends the pipelines it holds, and the one saved holds the list's.
//! `serve` takes its requests a line at a time from standard input and
//! answers them on several threads, naming records' host pipelines or
//! building them, in its `serve` module.
//!
//! ```text
//! shipped <pipelines>                that book written, when asked to ship
//! pack <pipelines>                   that book written, when asked to pack
//! pack refused <why>                 that book not written, and why
//! keep <pipelines>                   the list read, when asked to keep
//! kept <book> <n> built|refused      one of the list made through the library
//! library <added> <mib>              the library saved, with what it gained
//! warm <pipelines>                   the book's pipelines, first of all
//! key <n> <key> [rays]               each one's key, when asked; rays when its
//!                                    compute program resolves traced hits or is
//!                                    listed for the lift
//! host <n> <hash>                    a host pipeline's own hash, when asked
//! host <n> refused <why>             the PC has no pipeline for it
//! at <n>                             building it now
//! made <n> <ms> <mib> built <hash>   built; the host pipeline's own hash
//! made <n> <ms> <mib> refused <why>  the PC has no pipeline for it
//! busy <n>                           still building it, every 30 s
//! ```
//!
//! `<mib>` is the physical memory the build took at its most beyond what
//! the process held before it, as a thread looking every 10 ms saw it. The
//! process ends with 0 once every pipeline asked for was tried, 1 when
//! whoever asked stops listening, 2 when the request does not read, 3
//! when the book does not, and 4 when the game's files do not read or the
//! book of its compute or pack pipelines cannot be written.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};

use super::book::{self, Entry, ShaderIndex};
use super::{host_build, left_out, library, shipped};

/// Keeps what the process makes in the pipeline library and saves it at
/// the end: `RAVANA_WARM_LIBRARY=1`.
static WARM_LIBRARY: Flag = Flag::new("RAVANA_WARM_LIBRARY", Rule::OnlyIfOne);

/// Runs the process quietly, on the efficiency cores at their lowest
/// clocks, as a warm going on while the game plays asks:
/// `RAVANA_WARM_QUIET=1`.
static WARM_QUIET: Flag = Flag::new("RAVANA_WARM_QUIET", Rule::OnlyIfOne);

/// How often the process's memory is looked at while it builds.
const LOOK_EVERY: Duration = Duration::from_millis(10);

/// How often the process says it is still building a pipeline, so the
/// launcher, which ends a process silent for minutes, keeps one the
/// driver takes long over.
const BUSY_EVERY: Duration = Duration::from_secs(30);

/// The exit code of a process whose listener went away.
const UNHEARD: u32 = 1;

/// The exit code of a request that does not read.
const UNREAD_REQUEST: u32 = 2;

/// The exit code of a book that does not read.
const UNREAD_BOOK: u32 = 3;

/// The exit code of game files that do not read, or a book of its compute
/// or pack pipelines that cannot be written.
const UNREAD_FILES: u32 = 4;

/// The list in the pipelines folder of the pipelines a process asked
/// `library` keeps in the pipeline library: a line each, the name of the
/// book holding it, `book` for the book of created pipelines, and its
/// number there.
pub const KEEP_LIST: &str = "library-keep.txt";

/// The name the keep list gives the book of created pipelines.
const OWN_BOOK: &str = "book";

/// What the launcher asks of a process.
#[derive(Debug, PartialEq, Eq)]
enum Request {
    /// Tell every pipeline's key.
    Keys,
    /// Tell these pipelines' host hashes, in this order.
    Hosts(Vec<usize>),
    /// Build these pipelines, in this order.
    Build(Vec<usize>),
    /// Write the book of the compute pipelines the game ships.
    Ship,
    /// Write the book of the graphics pipelines of the game's pipeline
    /// pack.
    Pack,
    /// Keep the pipelines of the keep list in the pipeline library, made
    /// again from them alone when true.
    Keep(bool),
    /// Serve requests from standard input, [`serve`].
    Serve,
}

/// The book `spec` asks of, by its folder under the book's own, none for
/// the book of created pipelines, and what it asks: `keys`, `hosts:` and
/// the numbers, or the numbers to build, after a book's name and a colon
/// or not; or `ship`, `pack`, `library`, `library again` or `serve`,
/// alone.
fn parse(spec: &str) -> Option<(Option<&'static str>, Request)> {
    let spec = spec.trim();
    if spec == "ship" {
        return Some((None, Request::Ship));
    }
    if spec == "pack" {
        return Some((None, Request::Pack));
    }
    if spec == "library" {
        return Some((None, Request::Keep(false)));
    }
    if spec == "library again" {
        return Some((None, Request::Keep(true)));
    }
    if spec == "serve" {
        return Some((None, Request::Serve));
    }
    let (named, spec) = shipped::BOOKS
        .iter()
        .find_map(|&name| {
            spec.strip_prefix(name)
                .and_then(|rest| rest.strip_prefix(':'))
                .map(|rest| (Some(name), rest))
        })
        .unwrap_or((None, spec));
    let request = if spec == "keys" {
        Request::Keys
    } else if let Some(numbers) = spec.strip_prefix("hosts:") {
        Request::Hosts(numbers_of(numbers)?)
    } else {
        Request::Build(numbers_of(spec)?)
    };
    Some((named, request))
}

/// The numbers `text` names: `<first>+<count>`, or listed with commas.
fn numbers_of(text: &str) -> Option<Vec<usize>> {
    if let Some((first, count)) = text.split_once('+') {
        let (first, count): (usize, usize) = (first.parse().ok()?, count.parse().ok()?);
        return Some((first..first.checked_add(count)?).collect());
    }
    text.split(',')
        .map(|number| number.trim().parse().ok())
        .collect()
}

/// `bytes` in lowercase hex.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// `text` on one line.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Writes `line` to `out` and flushes it; false when whoever listens went
/// away.
fn say(out: &mut impl Write, line: std::fmt::Arguments<'_>) -> bool {
    writeln!(out, "{line}").and_then(|()| out.flush()).is_ok()
}

/// Tells `out` the key of each of the entries of the book in `folder` by
/// its number, with `rays` after it, where the game keeps host structures,
/// for one whose compute program resolves traced rays' hits or is listed
/// for the lift, which such a game makes as no other does, its container
/// read through the `shaders` index; false when whoever listens went away.
fn tell_keys(
    (folder, entries, shaders): (&Path, &[Entry], &ShaderIndex),
    out: &mut impl Write,
) -> bool {
    let mut file = crate::structures::wanted()
        .then(|| std::fs::File::open(folder.join(book::SHADERS)).ok())
        .flatten();
    for (number, entry) in entries.iter().enumerate() {
        let rays = file.as_mut().is_some_and(|file| {
            entry.stages.iter().any(|(stage, hash)| {
                book::stage_name(*stage) == Some("compute")
                    && book::container(file, shaders, hash)
                        .is_some_and(|container| of_rays(&container, left_out::HIT_RESOLVE))
            })
        });
        let mark = if rays { " rays" } else { "" };
        if writeln!(out, "key {number} {}{mark}", hex(&entry.key)).is_err() {
            return false;
        }
    }
    out.flush().is_ok()
}

/// Whether the compute program of `container` makes another pipeline
/// where host structures are kept: it resolves traced rays' hits, as
/// `resolve` names that program, which is left out without them, or it is
/// listed for the lift, its walks then host ray queries.
fn of_rays(container: &[u8], resolve: left_out::Named) -> bool {
    left_out::names(container, resolve)
        || ravana_programs::lift::listed(ravana_programs::lift::key(container))
}

/// The physical memory the process holds now.
fn held() -> u64 {
    ravana_sys::memory::process().working_set
}

/// The most physical memory the process has held since it was last set,
/// kept up to date by a thread of its own.
fn peak_watch() -> Arc<AtomicU64> {
    let most = Arc::new(AtomicU64::new(0));
    let watched = Arc::clone(&most);
    let _ = std::thread::Builder::new()
        .name(String::from("ravana warm memory"))
        .spawn(move || {
            loop {
                watched.fetch_max(held(), Ordering::Relaxed);
                std::thread::sleep(LOOK_EVERY);
            }
        });
    most
}

/// Starts the thread that tells standard output, every [`BUSY_EVERY`], of
/// the pipeline being built: its number plus 1 that the returned value
/// holds, 0 between pipelines.
fn busy_beat() -> Arc<AtomicU64> {
    let building = Arc::new(AtomicU64::new(0));
    let told = Arc::clone(&building);
    let _ = std::thread::Builder::new()
        .name(String::from("ravana warm busy"))
        .spawn(move || {
            loop {
                std::thread::sleep(BUSY_EVERY);
                let number = told.load(Ordering::Relaxed);
                if number != 0
                    && !say(
                        &mut std::io::stdout().lock(),
                        format_args!("busy {}", number - 1),
                    )
                {
                    return;
                }
            }
        });
    building
}

/// The record of `entry`, read from the book in `folder` with its
/// `shaders`; why there is none.
fn record_of(
    folder: &Path,
    entry: Option<&Entry>,
    shaders: &ShaderIndex,
) -> Result<super::record::Record, String> {
    let entry = entry.ok_or_else(|| String::from("no such pipeline in the book"))?;
    book::record_of(folder, entry, shaders)
        .ok_or_else(|| String::from("its entry in the book does not read"))
}

/// Makes the host pipeline of `entry`, read from the book in `folder` with
/// its `shaders`, on this thread and lets it go: its own hash, or why there
/// is none.
fn build(folder: &Path, entry: Option<&Entry>, shaders: &ShaderIndex) -> Result<String, String> {
    let record = record_of(folder, entry, shaders)?;
    host_build::make(&record)
        .map(|made| made.key.clone())
        .map_err(|why| why.to_string())
}

/// Tells `out` the host hash of each of the book's pipelines `numbers`
/// names, read from `folder` with its `shaders`, made of their kept
/// translations without making a pipeline; false when whoever listens went
/// away.
fn tell_hosts(
    (folder, entries, shaders): (&Path, &[Entry], &ShaderIndex),
    numbers: &[usize],
    out: &mut impl Write,
) -> bool {
    for &number in numbers {
        let host = record_of(folder, entries.get(number), shaders)
            .and_then(|record| host_build::host_key(&record).map_err(|why| why.to_string()));
        let told = match host {
            Ok((hash, _)) => say(out, format_args!("host {number} {hash}")),
            Err(why) => say(
                out,
                format_args!("host {number} refused {}", one_line(&why)),
            ),
        };
        if !told {
            return false;
        }
    }
    true
}

/// Writes the book of the compute pipelines the game in `RAVANA_GAME_DIR`
/// ships, of its shader archive and of this process's image, the game's
/// own prepared, with its libraries beside it, and tells how many it
/// holds; the process's exit code.
fn ship() -> u32 {
    let game = std::env::var_os("RAVANA_GAME_DIR").map(PathBuf::from);
    let image = std::env::current_exe().ok();
    let (Some(folder), Some(game), Some(image)) = (book::folder(), game, image) else {
        return UNREAD_FILES;
    };
    let written = shipped::write(
        &folder.join(shipped::FOLDER),
        &game.join(shipped::ARCHIVE),
        &shipped::images_of(&image),
    );
    match written {
        Ok(count)
            if say(
                &mut std::io::stdout().lock(),
                format_args!("shipped {count}"),
            ) =>
        {
            0
        }
        Ok(_) => UNHEARD,
        Err(_) => UNREAD_FILES,
    }
}

/// Writes the book of the graphics pipelines of the pipeline pack of the
/// game in `RAVANA_GAME_DIR` and tells how many it holds, or why it was
/// not written; the process's exit code.
fn pack() -> u32 {
    let written = std::env::var_os("RAVANA_GAME_DIR")
        .map(PathBuf::from)
        .ok_or_else(|| String::from("RAVANA_GAME_DIR names no game folder"))
        .and_then(|game| super::pack::write(&game));
    let mut out = std::io::stdout().lock();
    let told = match &written {
        Ok(count) => say(&mut out, format_args!("pack {count}")),
        Err(why) => say(&mut out, format_args!("pack refused {why}")),
    };
    match (told, written) {
        (false, _) => UNHEARD,
        (true, Ok(_)) => 0,
        (true, Err(_)) => UNREAD_FILES,
    }
}

/// The pipelines the keep list's `text` names, in its order: each one's
/// book, by its folder's name under the book's own, none for the book of
/// created pipelines, and its number; lines that do not read are passed
/// over.
fn keep_list(text: &str) -> Vec<(Option<&'static str>, usize)> {
    text.lines()
        .filter_map(|line| {
            let (name, number) = line.trim().split_once(' ')?;
            let named = if name == OWN_BOOK {
                None
            } else {
                Some(*shipped::BOOKS.iter().find(|&&known| known == name)?)
            };
            Some((named, number.trim().parse().ok()?))
        })
        .collect()
}

/// A book read: its folder, its pipelines and its shaders' index.
type Read = (PathBuf, Vec<Entry>, ShaderIndex);

/// The books in `folder` that `wanted` names, each read once, by name;
/// none when one does not read.
fn books_of(
    folder: &Path,
    wanted: &[(Option<&'static str>, usize)],
) -> Option<HashMap<Option<&'static str>, Read>> {
    let mut books = HashMap::new();
    for &(named, _) in wanted {
        if books.contains_key(&named) {
            continue;
        }
        let place = named.map_or_else(|| folder.to_path_buf(), |name| folder.join(name));
        let (entries, shaders) = book::read_book(&place).ok()?;
        books.insert(named, (place, entries, shaders));
    }
    Some(books)
}

/// Makes every pipeline of the keep list through the pipeline library, on
/// half the processor's threads, telling standard output of each, then
/// saves the library and tells what it gained; the process's exit code.
/// Asked `again`, the library is made again from the list alone: the kept
/// one only lends what it holds, so the library saved holds the list's
/// pipelines and nothing else.
fn keep(again: bool) -> u32 {
    if again {
        library::compact();
    }
    let Some(folder) = book::folder() else {
        return UNREAD_BOOK;
    };
    let Ok(text) = std::fs::read_to_string(folder.join(KEEP_LIST)) else {
        return UNREAD_REQUEST;
    };
    let wanted = keep_list(&text);
    let Some(books) = books_of(&folder, &wanted) else {
        return UNREAD_BOOK;
    };
    let stdout = std::io::stdout();
    if !say(&mut stdout.lock(), format_args!("keep {}", wanted.len())) {
        return UNHEARD;
    }
    let next = AtomicUsize::new(0);
    let heard = AtomicBool::new(true);
    let threads = (std::thread::available_parallelism().map_or(2, usize::from) / 2).max(1);
    std::thread::scope(|scope| {
        for worker in 0..threads.min(wanted.len()) {
            let _ = super::pipeline_thread(format!("ravana warm pipelines {worker}")).spawn_scoped(
                scope,
                || {
                    while heard.load(Ordering::Relaxed) {
                        let Some(&(named, number)) =
                            wanted.get(next.fetch_add(1, Ordering::Relaxed))
                        else {
                            break;
                        };
                        let Some((place, entries, shaders)) = books.get(&named) else {
                            continue;
                        };
                        let outcome = match build(place, entries.get(number), shaders) {
                            Ok(_) => "built",
                            Err(_) => "refused",
                        };
                        let name = named.unwrap_or(OWN_BOOK);
                        if !say(
                            &mut stdout.lock(),
                            format_args!("kept {name} {number} {outcome}"),
                        ) {
                            heard.store(false, Ordering::Relaxed);
                        }
                    }
                },
            );
        }
    });
    if !heard.load(Ordering::Relaxed) {
        return UNHEARD;
    }
    host_build::save(true);
    let counts = library::opened().map_or_else(library::Counts::default, library::Library::counts);
    let told = say(
        &mut stdout.lock(),
        format_args!("library {} {}", counts.added, counts.bytes >> 20),
    );
    if told { 0 } else { UNHEARD }
}

/// Builds the pipelines of the book `spec` names, telling standard output
/// of each, or tells their keys, or writes the book of the game's compute
/// pipelines or of its pipeline pack's graphics pipelines; the process's
/// exit code.
pub fn run(spec: &str) -> u32 {
    if WARM_QUIET.on() {
        let _ = ravana_sys::process::run_quietly();
    }
    let Some((named, request)) = parse(spec) else {
        return UNREAD_REQUEST;
    };
    if request == Request::Ship {
        return ship();
    }
    if let Request::Keep(again) = request {
        return keep(again);
    }
    if request == Request::Pack {
        return pack();
    }
    if request == Request::Serve {
        if !WARM_LIBRARY.on() {
            library::turn_off();
        }
        return book::folder().map_or(UNREAD_BOOK, serve::serve);
    }
    let Some((folder, (entries, shaders))) = book::folder()
        .map(|folder| named.map_or_else(|| folder.clone(), |name| folder.join(name)))
        .and_then(|folder| Some((folder.clone(), book::read_book(&folder).ok()?)))
    else {
        return UNREAD_BOOK;
    };
    let stdout = std::io::stdout();
    if !say(&mut stdout.lock(), format_args!("warm {}", entries.len())) {
        return UNHEARD;
    }
    let numbers = match request {
        Request::Keys => {
            let book = (folder.as_path(), entries.as_slice(), &shaders);
            return u32::from(!tell_keys(book, &mut stdout.lock()));
        }
        Request::Hosts(numbers) => {
            let book = (folder.as_path(), entries.as_slice(), &shaders);
            return u32::from(!tell_hosts(book, &numbers, &mut stdout.lock()));
        }
        Request::Build(numbers) => numbers,
        Request::Ship | Request::Keep(_) | Request::Pack | Request::Serve => {
            return UNREAD_REQUEST;
        }
    };
    let into_library = WARM_LIBRARY.on();
    if !into_library {
        library::turn_off();
    }
    let peak = peak_watch();
    let building = busy_beat();
    for number in numbers {
        if !say(&mut stdout.lock(), format_args!("at {number}")) {
            return UNHEARD;
        }
        building.store(
            u64::try_from(number).map_or(0, |number| number.saturating_add(1)),
            Ordering::Relaxed,
        );
        let before = held();
        peak.store(before, Ordering::Relaxed);
        let started = Instant::now();
        let made = build(&folder, entries.get(number), &shaders);
        building.store(0, Ordering::Relaxed);
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        let mib = peak
            .load(Ordering::Relaxed)
            .max(held())
            .saturating_sub(before)
            >> 20;
        let told = match made {
            Ok(hash) => say(
                &mut stdout.lock(),
                format_args!("made {number} {ms:.1} {mib} built {hash}"),
            ),
            Err(why) => say(
                &mut stdout.lock(),
                format_args!("made {number} {ms:.1} {mib} refused {}", one_line(&why)),
            ),
        };
        if !told {
            return UNHEARD;
        }
    }
    if into_library {
        host_build::save(true);
    }
    0
}

mod serve;

#[cfg(test)]
mod tests;
