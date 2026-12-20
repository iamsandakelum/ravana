//! `ravana-bench compare <game folder> [--first <n>] [--only <hashes>]
//! [--named <words>] [--save <folder>] [--cut-offs] [--base <settings>]
//! [--seeds <n>] [--seed-from <n>] [--one-kind] [--replaced]
//! [--replace-from <folder>] [--records <class>] [--timed <n>] [--graphics]
//! [<switch>=<value>...]`: the corpus compared on the card. Every compute
//! program of the game's shader archive is translated two ways, as today
//! and with the named switches, and run on the card on the same made-up
//! inputs: a view heap of buffers and textures of known contents at the
//! places its tables name, and of the kind it picks at every slot it picks
//! from at places it computes, its tables' starts and constants in its user
//! data, its root views, and two by two groups. A program that picks views
//! of more than one kind from one table runs on inputs of zeros, each kind
//! shown from the slot its constant byte names.
//! What each run leaves in the views it writes is compared byte for byte; a
//! lost card is made again and the program run once more. Today's form runs
//! twice, and more where the switched form differs, and a program whose own
//! runs differ, by the order of atomics or a race, is counted apart. With no
//! switch named both ways are today's, run three times, and every program
//! must come out equal. Programs whose views the check cannot make, and
//! those the switches leave as they were, are counted by why; a line names
//! each program that differs, or whose own runs do, with the views and
//! dwords it differs in, and an equal program whose run leaves every view
//! it writes as the inputs made it is counted apart. With `--first`, only
//! the first programs that come to the card are run; with `--only`, only the programs of the short hashes
//! it lists, a comma between, and with `--named`, only those whose names
//! hold one of the words it lists, each told with the views it reads; with
//! `--save`, both forms of each program run are written to the folder it
//! names as `<short>.today.dxil` and `<short>.switched.dxil`; with
//! `--poke t<table>+<byte>:<dword>[+<stride>x<count>]=<value>`, given again
//! or with a comma between, the buffer view at that byte of that table
//! holds the value at that dword, and at `count` dwords `stride` apart,
//! numbers in decimal or after `0x`, where its made-up dwords would be, in
//! every program run that reads the table; with `--stride
//! t<table>+<byte>=<bytes>` that view's elements are that many bytes apart
//! where the program indexes it. With `--cut-offs`, both forms report their
//! events in a view of their own, compared with the rest, and the programs
//! whose lanes a form cut off at a loop's limit are counted and named for
//! each form, and a run whose halves of a console wave gave up a meeting
//! tells how many. With `--base`, its settings, `name=value` with a comma
//! between, make today's form, and the switched form where the switch
//! settings do not name them; `RAVANA_HOST_FLOAT` among either sets an
//! NVIDIA card's float forms for the form it makes. With `--seeds`, each program runs on that
//! many sets of random inputs in place of the made-up ones, the same
//! places and kinds of views holding 0, 1.0, floats from -8 to 8, whole
//! numbers below 64, bytes, every bit set or any bits, and its root
//! constants whole numbers from 1 to 16: it is equal only where it is on
//! every set, and the sets whose runs wrote anything are told; with
//! `--seed-from`, the sets start at the one it names rather than the
//! first, so a set some program differs on can be run alone. With
//! `--one-kind`, a program that picks views of more than one kind from the
//! heap or a table at places it computes runs on its inputs as any other,
//! every slot it picks from showing the first of those kinds, which a pick
//! of another kind reads as the card reads a view of another kind there,
//! as a program does where its random places land on a view made for a
//! table; and a slot read both raw and typed shows the typed view, which
//! the raw reads read as a game run does on NVIDIA's cards. With
//! `--replaced`, a form whose settings make the runtime take the built-in
//! replacement written for its program runs that replacement, under the
//! root signature of the translation the runtime makes for it then, where
//! the replacement binds only what that translation declares, runs its
//! group and was written against its interface, as the runtime checks; and
//! with `--replace-from`, the compiled `<short>.compute.dxil` in the folder
//! it names stands in for that built-in replacement where one is there, to
//! try a program without building Ravana again. Tables are read through
//! lists of the heap slots each table's views take, and their constant
//! buffers through views, as the check makes no title memory to read them
//! at. Where a form reads buffers through their records
//! (`RAVANA_BUFFER_RECORDS=1`), each buffer view for reading lies in made-up
//! title memory, by turns in the fed graphics heap, a buffer object's pages,
//! half of a split page, or where its record is not exact: the image of the
//! heap holds each one's record, the console's descriptor of the same bytes
//! its view shows as the device methods write it, a structured one of the
//! entry's binding stride where that is more than a byte, the buffer then cut
//! to whole elements; the copies run, the directory and the fault list are
//! bound and the host words set; and a form's view of an entry it reads only
//! through a record that reads by address shows a decoy, so it is equal
//! only where it reads by address. With `--records`, every such buffer lies
//! in the one class it names, `fed`, `object`, `split` or `inexact`. A run
//! that records a page without a copy is counted and named. Each program
//! run tells its outcome on the error stream as it comes, a program that
//! differs with the buffers read through records and where each lies. With
//! `--timed`, the first programs run, as many as it names, have each form's
//! card time of a dispatch taken, the median of seven, the made-up buffers
//! in video memory the CPU writes for those runs. Every program both
//! forms translate counts its DXIL bytes and translation time to its form,
//! and every program a form refuses is counted by form; with `--graphics`,
//! graphics programs are translated both ways too and counted apart, never
//! run. A container the archive holds more than once is run once.

mod title;
mod views;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, sync_channel};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use ravana_d3d::Gpu;
use ravana_d3d::probe::Vendor;
use ravana_programs::archive::{self, Record};
use ravana_programs::container::{Container, Tag};
use ravana_programs::dxil::container::Kind;
use ravana_programs::emit::binding::{
    CUT_OFF, DIRECTORY_SLOT, EVENT_BYTES, FAULTS_SLOT, GIVEN_UP, HostWord, IMAGE_SLOT, WordKind,
    split_first,
};
use ravana_programs::emit::switches::{
    buffer_records, host_float, ladder_switches, lower_switches,
};
use ravana_programs::emit::translate::{HostProgram, Options, translate};
use ravana_programs::lower::options::HostFacts;
use ravana_programs::lower::reads::{Reads, collected};
use ravana_programs::native::{self, Binding, RootKind, Stage};
use ravana_programs::replace::{self, Replacement};

use crate::lowering::{ADDRESS_RUN, card_options};
use title::Class;
use views::{
    COPIES, EVENTS_VIEW, NULL_SLOT, Poke, Stride, TIMED_RUNS, Views, Written, made, makes, placed,
    ran, ran_faulting, salted, timed, unran,
};

/// The game's shader archive, in its folder.
const ARCHIVE: &str = "shaders.rpf";

/// Whether the forms report their events and runs bind the view they land
/// in, as `--cut-offs` asks.
static CUT_OFFS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether a program picking views of several kinds at one slot, or reading
/// a slot both raw and typed, runs with one view there, as `--one-kind`
/// asks.
static ONE_KIND: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The translations held ahead of the card's runs.
const AHEAD: usize = 64;

/// The programs named under each outcome of the report.
const NAMED: usize = 40;

/// Today's form's runs past its first two where the switched form left
/// different bytes, to tell a program whose own runs differ now and then.
const AGAIN: usize = 4;

/// The differing dwords told of each view that differs.
const SHOWN: usize = 4;

/// How long the card is left after it is lost before it is made again.
const SETTLE: Duration = Duration::from_secs(2);

/// The tries at making the card again on the vendor's adapter: two
/// minutes in all, as a card the driver resets after a hang can take more
/// than half of one to come back.
const TRIES: usize = 60;

/// What the command line asks.
struct Asked {
    /// The programs run at most.
    first: usize,
    /// The only programs run, by short hash, where given.
    only: Option<BTreeSet<String>>,
    /// The folder both forms of each program run are written to, where
    /// given.
    save: Option<PathBuf>,
    /// The only programs run, by words their names hold, where given.
    named: Option<Vec<String>>,
    /// The switch settings, by name.
    settings: BTreeMap<String, String>,
    /// The dwords set in made-up views in place of the made-up ones.
    pokes: Vec<Poke>,
    /// The strides given made-up views in place of the made-up ones.
    strides: Vec<Stride>,
    /// Whether both forms report the lanes they cut off at a loop's limit.
    cut_offs: bool,
    /// The settings both forms take where the switch settings do not name
    /// them, by name.
    base: BTreeMap<String, String>,
    /// The sets of random inputs each program runs on; 0 for the made-up
    /// inputs.
    seeds: u32,
    /// The first set of random inputs each program runs on.
    seed_from: u32,
    /// Whether a slot picked or read as views of several kinds shows one.
    one_kind: bool,
    /// Whether a form runs the built-in replacement its settings make the
    /// runtime take.
    replaced: bool,
    /// The folder whose compiled replacements stand in for the built-in
    /// ones, where given.
    replace_from: Option<PathBuf>,
    /// The one class every buffer read through records lies in, where
    /// given.
    records: Option<Class>,
    /// The first programs run whose forms' card times are taken.
    timed: usize,
    /// Which programs are translated.
    programs: Programs,
}

/// Which programs a comparison translates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Programs {
    /// The compute programs, which it runs.
    Compute,
    /// Every program, the graphics ones translated both ways and counted,
    /// never run.
    Every,
}

impl Asked {
    /// Whether the program of short hash `short` and name `name` is run:
    /// one `--only` lists, where it lists any, whose name holds a word
    /// `--named` gives, where it gives any.
    fn wants(&self, short: &str, name: &str) -> bool {
        let name = name.to_lowercase();
        self.only.as_ref().is_none_or(|only| only.contains(short))
            && self
                .named
                .as_ref()
                .is_none_or(|words| words.iter().any(|word| name.contains(word.as_str())))
    }
}

/// A program translated both ways, with what each way reads.
struct Pair {
    /// Its short hash.
    short: String,
    /// Its name in the archive.
    name: String,
    /// Today's form and what it reads.
    today: (HostProgram, Reads),
    /// The switched form and what it reads.
    switched: (HostProgram, Reads),
    /// What translating it each way took.
    translated: Translated,
    /// Its console program's bindings.
    bindings: Vec<Binding>,
}

impl Pair {
    /// Whether both forms are one program.
    fn same(&self) -> bool {
        self.today.0.finished.container == self.switched.0.finished.container
    }

    /// Whether either form reads buffers through their records.
    fn records(&self) -> bool {
        reads_records(&self.today.0) || reads_records(&self.switched.0)
    }
}

/// Whether `program` reads buffers through their records: binds the image
/// of the view heap.
fn reads_records(program: &HostProgram) -> bool {
    program.finished.root_srvs.contains(&IMAGE_SLOT)
}

/// What translating a program both ways took: each form's DXIL bytes and
/// time, and whether a form reads records.
#[derive(Debug, Clone, Copy, Default)]
struct Translated {
    /// Each form's DXIL bytes, today's first.
    bytes: [u64; 2],
    /// Each form's translation time.
    time: [Duration; 2],
    /// Whether a form reads buffers through their records.
    records: bool,
}

/// What became of a container.
enum Found {
    /// Both forms of a compute program, for the card.
    Pair(Box<Pair>),
    /// Both forms of a graphics program, translated only.
    Graphics(Translated),
    /// A form refused: today's, else the switched one where today's took
    /// it; of a graphics program where `graphics`.
    Refused {
        /// The form, today's 0 and the switched one 1.
        form: usize,
        /// Whether it is a graphics program.
        graphics: bool,
    },
    /// None, for this reason: not a compute program, or a replacement
    /// that cannot stand in.
    Left(&'static str),
}

/// The translation figures of programs both forms translate, of one kind
/// of program.
#[derive(Debug, Default)]
struct Totals {
    /// The programs.
    programs: usize,
    /// Of them, those a form reads records in.
    records: usize,
    /// Each form's DXIL bytes, today's first.
    bytes: [u64; 2],
    /// Each form's translation time.
    time: [Duration; 2],
    /// Each form's DXIL bytes of the programs reading records.
    records_bytes: [u64; 2],
    /// Each form's translation time of the programs reading records.
    records_time: [Duration; 2],
    /// The programs each form refused, the switched form's only where
    /// today's took them.
    refused: [usize; 2],
}

impl Totals {
    /// Counts the program `translated` tells of.
    fn add(&mut self, translated: Translated) {
        self.programs += 1;
        self.records += usize::from(translated.records);
        for form in 0..2 {
            self.bytes[form] += translated.bytes[form];
            self.time[form] += translated.time[form];
            if translated.records {
                self.records_bytes[form] += translated.bytes[form];
                self.records_time[form] += translated.time[form];
            }
        }
    }
}

/// What the comparison found, program by program.
#[derive(Default)]
struct Tally {
    /// Containers by what was left out, and why.
    left: BTreeMap<&'static str, usize>,
    /// Programs whose two forms are one program, not run twice.
    unchanged: usize,
    /// Programs run on inputs of zeros.
    zeros: usize,
    /// Programs run, by outcome.
    equal: usize,
    /// Of the programs equal, those that left every view they write as it
    /// was made, by short hash and name.
    untouched: Vec<(String, String)>,
    /// Programs whose forms left different bytes, by short hash and name.
    differ: Vec<(String, String)>,
    /// Programs whose today's form left different bytes in its own runs.
    uneven: Vec<(String, String)>,
    /// Programs the card lost, with the card made again.
    lost: Vec<(String, String)>,
    /// Programs whose lanes today's form cut off at a loop's limit, with
    /// how many, by short hash and name.
    cut_today: Vec<(String, String, u32)>,
    /// The same for the switched form.
    cut_switched: Vec<(String, String, u32)>,
    /// The compute programs translated both ways.
    compute: Totals,
    /// The graphics programs translated both ways.
    graphics: Totals,
    /// Programs run whose forms read records.
    recorded: usize,
    /// Programs whose runs recorded a page without a copy, with how many,
    /// by short hash and name.
    faulted: Vec<(String, String, usize)>,
    /// Each timed program's card time of each form, today's first.
    timed: Vec<(String, [Duration; 2])>,
}

impl Tally {
    /// The pair `found` brings, its translation figures counted; none for
    /// a program left out, refused or not run, each counted.
    fn taken(&mut self, found: Found) -> Option<Box<Pair>> {
        match found {
            Found::Left(why) => *self.left.entry(why).or_default() += 1,
            Found::Refused { form, graphics } => {
                let totals = if graphics {
                    &mut self.graphics
                } else {
                    &mut self.compute
                };
                totals.refused[form] += 1;
            }
            Found::Graphics(translated) => self.graphics.add(translated),
            Found::Pair(pair) => {
                self.compute.add(pair.translated);
                return Some(pair);
            }
        }
        None
    }

    /// Notes the pages `pair`'s runs reached without a copy, `faults`, and
    /// its forms' card times where `times` holds them, telling each.
    fn measured(&mut self, pair: &Pair, faults: usize, times: Option<[Duration; 2]>) {
        if faults > 0 {
            eprintln!("    {faults} pages reached by address without a copy");
            self.faulted
                .push((pair.short.clone(), pair.name.clone(), faults));
        }
        if let Some(times) = times {
            eprintln!(
                "    card time: today's form {:.1} us, the switched form {:.1} us",
                micros(times[0]),
                micros(times[1])
            );
            self.timed.push((pair.short.clone(), times));
        }
    }

    /// Counts how `pair`, run on `views`, came out, `outcome`, telling
    /// where its forms differ, and the buffers it reads through records
    /// where they do; whether the card was lost.
    fn came_out(
        &mut self,
        pair: &Pair,
        views: &Views,
        outcome: ravana_d3d::D3dResult<Outcome>,
    ) -> bool {
        let named = (pair.short.clone(), pair.name.clone());
        match outcome {
            Ok(Outcome::Equal) => self.equal += 1,
            Ok(Outcome::Untouched) => {
                self.equal += 1;
                self.untouched.push(named);
            }
            Ok(Outcome::Differ(differing)) => {
                for view in differing {
                    eprintln!("    {view}");
                }
                for record in views.records_told() {
                    eprintln!("    read through its record: {record}");
                }
                self.differ.push(named);
            }
            Ok(Outcome::Uneven(differing)) => {
                for view in differing {
                    eprintln!("    {view}");
                }
                self.uneven.push(named);
            }
            Ok(Outcome::Left(why)) => *self.left.entry(why).or_default() += 1,
            Err(_) => {
                self.lost.push(named);
                return true;
            }
        }
        false
    }

    /// Notes the lanes today's form and the switched one of `pair` cut off
    /// at a loop's limit, `cut`, where either did, telling it as it comes.
    fn cut_off(&mut self, pair: &Pair, cut: [u32; 2]) {
        for (lanes, list, form) in [
            (cut[0], &mut self.cut_today, "today's"),
            (cut[1], &mut self.cut_switched, "the switched"),
        ] {
            if lanes > 0 {
                eprintln!("    {form} form cut off {lanes} lanes at a loop's limit");
                list.push((pair.short.clone(), pair.name.clone(), lanes));
            }
        }
    }
}

/// Compares the corpus of the archive in `game_dir` on the card, today's
/// form against the one the switch settings in `args` make.
///
/// # Errors
///
/// Returns why the arguments, the archive or the card cannot be had.
pub(crate) fn run(game_dir: &Path, args: &[String]) -> Result<()> {
    let asked = asked(args)?;
    CUT_OFFS.store(asked.cut_offs, Ordering::Relaxed);
    ONE_KIND.store(asked.one_kind, Ordering::Relaxed);
    let path = game_dir.join(ARCHIVE);
    let data = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
    let records: Vec<Record<'_>> = archive::records(&data).collect();
    let next = AtomicUsize::new(0);
    let seen = Mutex::new(BTreeSet::new());
    let (send, receive) = sync_channel::<Found>(AHEAD);
    let workers = crate::corpus::workers();
    let tally = std::thread::scope(|scope| {
        for _ in 0..workers {
            let send = send.clone();
            let (records, next, asked, seen) = (&records, &next, &asked, &seen);
            scope.spawn(move || {
                let today = options(|name| asked.base.get(name).cloned(), asked.cut_offs);
                let switched = options(
                    |name| {
                        asked
                            .settings
                            .get(name)
                            .or_else(|| asked.base.get(name))
                            .cloned()
                    },
                    asked.cut_offs,
                );
                while let Some(record) = records.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let Ok(container) = record.unpack() else {
                        continue;
                    };
                    let short = short_of(&container);
                    let name = record.name.map_or_else(
                        || format!("record at {:#x}", record.offset),
                        ToOwned::to_owned,
                    );
                    if !asked.wants(&short, &name)
                        || !seen
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .insert(short.clone())
                    {
                        continue;
                    }
                    let found = if compute(&container) {
                        found(&container, (short, name), (&today, &switched), asked)
                    } else if asked.programs == Programs::Every {
                        graphics(
                            &container,
                            (&today, &switched),
                            !rotation(&short).is_multiple_of(2),
                        )
                    } else {
                        Found::Left(NOT_COMPUTE)
                    };
                    if send.send(found).is_err() {
                        return;
                    }
                }
            });
        }
        drop(send);
        compare_all(receive, &asked)
    })?;
    let told = |settings: &BTreeMap<String, String>| -> Vec<String> {
        settings
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect()
    };
    let named = told(&asked.settings);
    let base = told(&asked.base);
    print!("{}", report(&tally, (&named, &base), asked.seeds));
    Ok(())
}

/// What the arguments `args` ask: `--first <n>`, `--only <hashes>`,
/// `--named <words>`, `--save <folder>`, `--base <settings>`, `--seeds
/// <n>`, `--seed-from <n>`, `--one-kind`, `--replaced`, `--replace-from
/// <folder>`, `--records <class>`, `--timed <n>`, `--graphics` and switch
/// settings, `name=value` each.
///
/// # Errors
///
/// Refuses a flag without its value, a class no buffer lies in and a
/// setting without `=`.
fn asked(args: &[String]) -> Result<Asked> {
    let mut asked = Asked {
        first: usize::MAX,
        only: None,
        save: None,
        named: None,
        settings: BTreeMap::new(),
        pokes: Vec::new(),
        strides: Vec::new(),
        cut_offs: false,
        base: BTreeMap::new(),
        seeds: 0,
        seed_from: 1,
        one_kind: false,
        replaced: false,
        replace_from: None,
        records: None,
        timed: 0,
        programs: Programs::Compute,
    };
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--first" => {
                let count = args.next().context("--first takes a count")?;
                asked.first = count.parse().context("--first takes a count")?;
            }
            "--save" => {
                let folder = args.next().context("--save takes a folder")?;
                asked.save = Some(PathBuf::from(folder));
            }
            "--named" => {
                let words = args.next().context("--named takes words")?;
                asked.named = Some(
                    words
                        .split(',')
                        .map(|word| word.trim().to_lowercase())
                        .collect(),
                );
            }
            "--poke" => {
                let pokes = args.next().context("--poke takes dwords to set")?;
                for spec in pokes.split(',') {
                    asked.pokes.push(poke(spec.trim())?);
                }
            }
            "--stride" => {
                let strides = args.next().context("--stride takes strides to give")?;
                for spec in strides.split(',') {
                    asked.strides.push(stride(spec.trim())?);
                }
            }
            "--cut-offs" => asked.cut_offs = true,
            "--one-kind" => asked.one_kind = true,
            "--replaced" => asked.replaced = true,
            "--graphics" => asked.programs = Programs::Every,
            "--records" | "--timed" => measuring(&mut asked, arg, args.next())?,
            "--replace-from" => {
                let folder = args.next().context("--replace-from takes a folder")?;
                asked.replace_from = Some(PathBuf::from(folder));
            }
            "--seeds" => {
                let count = args.next().context("--seeds takes a count")?;
                asked.seeds = count.parse().context("--seeds takes a count")?;
            }
            "--seed-from" => {
                let first = args.next().context("--seed-from takes a set")?;
                asked.seed_from = first.parse().context("--seed-from takes a set")?;
            }
            "--base" => {
                let settings = args.next().context("--base takes settings")?;
                for setting in settings.split(',') {
                    let Some((name, value)) = setting.split_once('=') else {
                        bail!("a base setting is name=value: {setting}");
                    };
                    asked
                        .base
                        .insert(name.trim().to_owned(), value.trim().to_owned());
                }
            }
            "--only" => {
                let hashes = args.next().context("--only takes short hashes")?;
                asked.only = Some(
                    hashes
                        .split(',')
                        .map(|hash| hash.trim().to_owned())
                        .collect(),
                );
            }
            setting => {
                let Some((name, value)) = setting.split_once('=') else {
                    bail!("a switch setting is name=value: {setting}");
                };
                asked
                    .settings
                    .insert(name.trim().to_owned(), value.trim().to_owned());
            }
        }
    }
    Ok(asked)
}

/// Sets in `asked` what the flag `flag` asks, the records' layout or the
/// programs timed, its value the argument `value` after it: `--records
/// <class>` or `--timed <n>`.
///
/// # Errors
///
/// Refuses a flag without its value and a class no buffer lies in.
fn measuring(asked: &mut Asked, flag: &str, value: Option<&String>) -> Result<()> {
    if flag == "--records" {
        let class = value.context("--records takes a class")?;
        asked.records =
            Some(Class::named(class).with_context(|| {
                format!("--records takes fed, object, split or inexact: {class}")
            })?);
    } else {
        let count = value.context("--timed takes a count")?;
        asked.timed = count.parse().context("--timed takes a count")?;
    }
    Ok(())
}

/// The poke `spec` gives, `t<table>+<byte>:<dword>[+<stride>x<count>]=<value>`.
///
/// # Errors
///
/// Refuses a spec of another shape or a number that is none.
fn poke(spec: &str) -> Result<Poke> {
    let shape = || format!("a poke is t<table>+<byte>:<dword>[+<stride>x<count>]=<value>: {spec}");
    let (place, value) = spec.split_once('=').with_context(shape)?;
    let (view, dwords) = place.split_once(':').with_context(shape)?;
    let (table, byte) = view
        .strip_prefix('t')
        .and_then(|view| view.split_once('+'))
        .with_context(shape)?;
    let (dword, run) = dwords.split_once('+').unwrap_or((dwords, "1x1"));
    let (stride, count) = run.split_once('x').with_context(shape)?;
    Ok(Poke {
        table: number(table)?,
        byte: number(byte)?,
        dword: number(dword)?,
        stride: number(stride)?,
        count: number(count)?,
        value: number(value)?,
    })
}

/// The stride `spec` gives, `t<table>+<byte>=<bytes>`.
///
/// # Errors
///
/// Refuses a spec of another shape or a number that is none.
fn stride(spec: &str) -> Result<Stride> {
    let shape = || format!("a stride is t<table>+<byte>=<bytes>: {spec}");
    let (view, bytes) = spec.split_once('=').with_context(shape)?;
    let (table, byte) = view
        .strip_prefix('t')
        .and_then(|view| view.split_once('+'))
        .with_context(shape)?;
    Ok(Stride {
        table: number(table)?,
        byte: number(byte)?,
        bytes: number(bytes)?,
    })
}

/// The number `text` gives, in decimal or after `0x`.
///
/// # Errors
///
/// Refuses text that is no such number.
fn number(text: &str) -> Result<u32> {
    let text = text.trim();
    let parsed = match text.strip_prefix("0x") {
        Some(hex) => u32::from_str_radix(hex, 16),
        None => text.parse(),
    };
    parsed.with_context(|| format!("not a number: {text}"))
}

/// What the translation is told for the check: this machine's card, its
/// view indices past the made-up heap sent to its view of nothing, its
/// tables' constant buffers read through views, its events reported where
/// `cut_offs`, its buffers read through their records with the fed heap
/// first and split pages where `RAVANA_BUFFER_RECORDS` is `1`, as a game
/// run's address map lays them out, no texture or buffer read through a
/// handle, as the made-up heap lays out no region of handles whatever a
/// game run's switches ask, and the switches `read` gives by name,
/// `RAVANA_HOST_FLOAT` among them setting an NVIDIA card's float forms as a
/// game run's switch does.
fn options(read: impl Fn(&str) -> Option<String> + Copy, cut_offs: bool) -> Options {
    let card = card_options();
    let float_forms = match read("RAVANA_HOST_FLOAT") {
        Some(text) if card.host.nvidia => host_float(Some(&text)),
        _ => card.host.float_forms,
    };
    let records = buffer_records(read);
    Options {
        host: HostFacts {
            null_slot: NULL_SLOT,
            raw_twins: 0,
            lists_by_address: false,
            events: cut_offs,
            float_forms,
            buffer_records: records,
            split_first: if records { split_first(ADDRESS_RUN) } else { 0 },
            copies_run: if records { COPIES } else { 0 },
            fed_path: records,
            image_records: false,
            buffer_handles: false,
            handle_base: 0,
            handles: 0,
            ..card.host
        },
        switches: lower_switches(read),
        ladder: ladder_switches(read),
    }
}

/// The short hash of `container`: the first bytes of its BLAKE3 hash, in
/// hexadecimal.
fn short_of(container: &[u8]) -> String {
    blake3::hash(container).as_bytes()[..8]
        .iter()
        .fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

/// Why a container that holds no compute program is left out.
const NOT_COMPUTE: &str = "not a compute program";

/// Whether the first program `container` holds of a stage the translation
/// takes is a compute program, read without translating it.
fn compute(container: &[u8]) -> bool {
    let Ok(parsed) = Container::parse(container) else {
        return false;
    };
    let Some(part) = parsed.part(Tag::DXIL).or_else(|| parsed.part(Tag::ACCC)) else {
        return false;
    };
    native::programs(part).is_ok_and(|programs| {
        programs
            .iter()
            .find(|program| matches!(program.stage, Stage::Vs | Stage::Ps | Stage::Cs | Stage::Ms))
            .is_some_and(|program| program.stage == Stage::Cs)
    })
}

/// Why a form the translator refuses is left out.
const UNTRANSLATED: &str = "the translator refuses it";

/// `container`, of the short hash and name `named`, translated the two ways
/// `forms` give, with what each reads and what translating it took, each
/// the built-in replacement its settings make the runtime take where
/// `asked` says so, the first form translated first for half the programs
/// by their hashes and the second for the others, so neither form's time
/// gains from caches the other warmed; or which form the translator
/// refuses, or why it is left out.
fn found(
    container: &[u8],
    (short, name): (String, String),
    forms: (&Options, &Options),
    asked: &Asked,
) -> Found {
    let made = |options: &Options| -> Result<(HostProgram, Reads, Duration), &'static str> {
        let runtime = asked
            .replaced
            .then(|| replaced_options(options))
            .filter(|runtime| replace::built_in_for(runtime, &short));
        let began = Instant::now();
        let Some(runtime) = runtime else {
            let (program, reads) = collected(|| translate(container, options));
            let took = began.elapsed();
            return program
                .map(|program| (program, reads, took))
                .map_err(|_| UNTRANSLATED);
        };
        let (program, reads) = collected(|| translate(container, &runtime));
        let took = began.elapsed();
        let program = program.map_err(|_| UNTRANSLATED)?;
        let replacement = replacement_of(&short, &runtime, asked.replace_from.as_deref())?;
        fits(&program, &replacement)?;
        Ok((replace::swapped(program, &replacement), reads, took))
    };
    let refused = |form: usize, why: &'static str| {
        if why == UNTRANSLATED {
            Found::Refused {
                form,
                graphics: false,
            }
        } else {
            Found::Left(why)
        }
    };
    let [today, switched] = if rotation(&short).is_multiple_of(2) {
        let today = made(forms.0);
        [today, made(forms.1)]
    } else {
        let switched = made(forms.1);
        [made(forms.0), switched]
    };
    let (today, today_reads, today_time) = match today {
        Ok(today) => today,
        Err(why) => return refused(0, why),
    };
    if today.kind != Kind::Compute {
        return Found::Left(NOT_COMPUTE);
    }
    let (switched, switched_reads, switched_time) = match switched {
        Ok(switched) => switched,
        Err(why) => return refused(1, why),
    };
    let translated = Translated {
        bytes: [&today, &switched].map(|program| program.finished.container.len() as u64),
        time: [today_time, switched_time],
        records: reads_records(&today) || reads_records(&switched),
    };
    Found::Pair(Box::new(Pair {
        short,
        name,
        today: (today, today_reads),
        switched: (switched, switched_reads),
        translated,
        bindings: bindings_of(container),
    }))
}

/// The bindings of the compute program `container` holds, read without
/// translating it; none where it holds none.
fn bindings_of(container: &[u8]) -> Vec<Binding> {
    let Ok(parsed) = Container::parse(container) else {
        return Vec::new();
    };
    let Some(part) = parsed.part(Tag::DXIL).or_else(|| parsed.part(Tag::ACCC)) else {
        return Vec::new();
    };
    native::programs(part)
        .ok()
        .and_then(|programs| {
            programs
                .into_iter()
                .find(|program| program.stage == Stage::Cs)
        })
        .map_or_else(Vec::new, |program| program.bindings)
}

/// The stride `bindings` give the elements of the table entry at byte
/// `byte` of the table of root slot `table`: the stride of the table's
/// binding starting latest at or before the byte's dword, as the
/// translation finds the entry's binding; 0 where none does.
fn binding_stride(bindings: &[Binding], (table, byte): (u32, u32)) -> u32 {
    bindings
        .iter()
        .filter(|binding| {
            binding.root == RootKind::Table
                && u32::from(binding.slot) == table
                && binding.table_offset <= byte / 4
        })
        .max_by_key(|binding| binding.table_offset)
        .map_or(0, |binding| binding.stride)
}

/// The graphics program `container` translated the two ways `forms` give,
/// for their bytes and times, the second first where `second_first`; or
/// which form the translator refuses, today's first.
fn graphics(container: &[u8], forms: (&Options, &Options), second_first: bool) -> Found {
    let mut translated = Translated::default();
    let mut order = [(0, forms.0), (1, forms.1)];
    if second_first {
        order.reverse();
    }
    let mut refused = [false; 2];
    for (form, options) in order {
        let began = Instant::now();
        let Ok(program) = translate(container, options) else {
            refused[form] = true;
            continue;
        };
        translated.time[form] = began.elapsed();
        translated.bytes[form] = program.finished.container.len() as u64;
        translated.records |= reads_records(&program);
    }
    match refused.iter().position(|&refused| refused) {
        Some(form) => Found::Refused {
            form,
            graphics: true,
        },
        None => Found::Graphics(translated),
    }
}

/// `options` as the runtime's are on a card whose view heap the built-in
/// replacements were written for: its null slot and the title slots it
/// keeps, no raw twins, the switches as they are.
fn replaced_options(options: &Options) -> Options {
    Options {
        host: HostFacts {
            null_slot: replace::NULL_SLOT,
            title_slots: replace::TITLE_SLOTS,
            raw_twins: 0,
            ..options.host
        },
        ..*options
    }
}

/// The replacement of the compute program of short hash `short`: the
/// compiled one of the folder `from` names, where one is there, else the
/// built-in one a host told `runtime` takes, the variant its switches ask
/// for where they ask for one.
///
/// # Errors
///
/// Returns why neither can be had.
fn replacement_of(
    short: &str,
    runtime: &Options,
    from: Option<&Path>,
) -> Result<Replacement, &'static str> {
    let name = format!("{short}.compute.dxil");
    if let Some(bytes) = from.and_then(|folder| std::fs::read(folder.join(&name)).ok()) {
        return replace::read(&name, bytes, String::from("a folder"))
            .map(|(_, replacement)| replacement)
            .map_err(|_| "the folder's replacement is refused");
    }
    replace::built_in(runtime, short, "compute")
        .ok_or("no built-in replacement")
        .and_then(|entry| {
            replace::read_built_in(entry)
                .map(|(_, replacement)| replacement)
                .map_err(|_| "the built-in replacement is refused")
        })
}

/// Whether `replacement` takes the place of the translation `program` as
/// the runtime lets it: binding only what the translation declares,
/// running its group and written against its interface.
///
/// # Errors
///
/// Returns which of them it fails.
fn fits(program: &HostProgram, replacement: &Replacement) -> Result<(), &'static str> {
    if replace::undeclared(program, replacement).is_some() {
        return Err("the replacement binds what its translation does not declare");
    }
    if replace::other_group(program, replacement).is_some() {
        return Err("the replacement runs another group than its translation");
    }
    if replace::other_interface(program, replacement).is_some() {
        return Err("the replacement was written against another translation");
    }
    Ok(())
}

/// Runs the pairs `receive` brings on the card as `asked` says, the
/// switched form skipped where it is today's program and a switch was named,
/// each outcome told on the error stream; past the first `--first` gives,
/// lets the translations stop.
///
/// # Errors
///
/// Returns why the card cannot be had.
fn compare_all(receive: Receiver<Found>, asked: &Asked) -> Result<Tally> {
    let mut gpu = Gpu::new().context("the card")?;
    let vendor = gpu.vendor().context("the card's vendor")?;
    let mut tally = Tally::default();
    let mut tried = 0;
    for found in receive {
        if tried >= asked.first {
            break;
        }
        let Some(pair) = tally.taken(found) else {
            continue;
        };
        if asked.only.is_some() || asked.named.is_some() {
            eprint!("{}", reads_told(&pair));
        }
        if pair.same() && !asked.settings.is_empty() {
            tally.unchanged += 1;
            continue;
        }
        let fitted = bindable(&pair).and_then(|()| placed(&[&pair.today.1, &pair.switched.1]));
        let mut views = match fitted {
            Ok(views) => views,
            Err(why) => {
                *tally.left.entry(why).or_default() += 1;
                continue;
            }
        };
        views.poke(&asked.pokes);
        views.strided(&asked.strides);
        if pair.records()
            && let Err(why) = views.titled((rotation(&pair.short), asked.records), |origin| {
                binding_stride(&pair.bindings, origin)
            })
        {
            *tally.left.entry(why).or_default() += 1;
            continue;
        }
        tried += 1;
        tally.recorded += usize::from(pair.records());
        if let Some(folder) = &asked.save {
            saved(folder, &pair)?;
        }
        let began = Instant::now();
        let timing = tried <= asked.timed;
        let (made_again, ran) = seeded(gpu, vendor, (&pair, &views), (asked, timing))?;
        gpu = made_again;
        let Seeded {
            outcome,
            cut,
            wrote,
            stopped,
            faults,
            times,
        } = ran;
        tally.cut_off(&pair, cut);
        tally.measured(&pair, faults, times);
        let told = match &outcome {
            Ok(Outcome::Equal) => String::from("equal"),
            Ok(Outcome::Untouched) => String::from("equal, every view it writes as it was made"),
            Ok(Outcome::Differ(_)) => String::from("differ"),
            Ok(Outcome::Uneven(_)) => String::from("uneven"),
            Ok(Outcome::Left(why)) => format!("left: {why}"),
            Err(error) => format!("lost: {error}"),
        };
        let ms = began.elapsed().as_millis();
        let zeros = if views.zeros() {
            tally.zeros += 1;
            " on zeros"
        } else {
            ""
        };
        let sets = sets_told(asked.seeds, (wrote, stopped));
        if matches!(
            outcome,
            Ok(Outcome::Equal | Outcome::Untouched | Outcome::Left(_))
        ) {
            eprintln!("{tried} {} {told}{zeros}{sets} {ms} ms", pair.short);
        } else {
            eprintln!(
                "{tried} {} {told}{zeros}{sets} {ms} ms ({})",
                pair.short, pair.name
            );
        }
        if tally.came_out(&pair, &views, outcome) {
            gpu = again(gpu, vendor)?;
        }
    }
    Ok(tally)
}

/// What the sets of inputs a program ran on came to.
struct Seeded {
    /// The outcome: the first set's that was not equal, else equal, or
    /// untouched where every set left every view it writes as made.
    outcome: ravana_d3d::D3dResult<Outcome>,
    /// The lanes each form cut off at a loop's limit, over every set.
    cut: [u32; 2],
    /// The sets whose runs wrote anything.
    wrote: u32,
    /// The set the outcome stood at, where it was not equal.
    stopped: Option<u32>,
    /// The pages the switched form's runs reached by address without a
    /// copy, over every set.
    faults: usize,
    /// Each form's card time, where taken.
    times: Option<[Duration; 2]>,
}

/// The rotation of the classes a program's buffers read through records
/// take by turns, from its short hash `short`, so that programs' first
/// buffers lie in every class.
fn rotation(short: &str) -> usize {
    short
        .get(..2)
        .and_then(|digits| usize::from_str_radix(digits, 16).ok())
        .unwrap_or(0)
}

/// The microseconds of `time`.
fn micros(time: Duration) -> f64 {
    time.as_secs_f64() * 1e6
}

/// Runs `pair` on `views` on `gpu` as [`compared`] does, on the made-up
/// inputs where `asked` names no sets, else on as many sets of random
/// inputs as it names one after another from the first it names, a lost
/// card made again on an adapter of `vendor` and the set run once more,
/// each set until one is not equal; with each form's card time taken on the
/// first set where `timing`; with the card.
///
/// # Errors
///
/// Returns why the card cannot be made again.
fn seeded(
    mut gpu: Gpu,
    vendor: Vendor,
    (pair, views): (&Pair, &Views),
    (asked, timing): (&Asked, bool),
) -> Result<(Gpu, Seeded)> {
    let (first, seeds) = (asked.seed_from, asked.seeds);
    let mut ran = Seeded {
        outcome: Ok(Outcome::Untouched),
        cut: [0; 2],
        wrote: 0,
        stopped: None,
        faults: 0,
        times: None,
    };
    let salts = if seeds == 0 {
        0..=0
    } else {
        first..=first.saturating_add(seeds - 1)
    };
    for salt in salts {
        salted(salt);
        let timing = timing && ran.times.is_none();
        let mut ran_both = compared(&mut gpu, pair, views, timing);
        if ran_both.is_err() {
            gpu = again(gpu, vendor)?;
            ran_both = compared(&mut gpu, pair, views, timing);
        }
        let (this, lanes) = match ran_both {
            Ok(compared) => {
                ran.faults += compared.faults;
                ran.times = ran.times.or(compared.times);
                (Ok(compared.outcome), compared.cut)
            }
            Err(error) => (Err(error), [0; 2]),
        };
        ran.cut = [
            ran.cut[0].saturating_add(lanes[0]),
            ran.cut[1].saturating_add(lanes[1]),
        ];
        match this {
            Ok(Outcome::Untouched) => {}
            Ok(Outcome::Equal) => {
                ran.wrote += 1;
                ran.outcome = Ok(Outcome::Equal);
            }
            other => {
                ran.outcome = other;
                ran.stopped = Some(salt);
                break;
            }
        }
    }
    salted(0);
    Ok((gpu, ran))
}

/// What a program's line tells of its sets of random inputs, `seeds` of
/// them: none for the made-up inputs; the set its outcome stood at where it
/// `stopped` at one, else how many of them its runs `wrote` anything on.
fn sets_told(seeds: u32, (wrote, stopped): (u32, Option<u32>)) -> String {
    match (seeds, stopped) {
        (0, _) => String::new(),
        (_, Some(salt)) => format!(" on set {salt} of {seeds}"),
        (_, None) => format!(", written on {wrote} of {seeds} sets"),
    }
}

/// Writes both forms of `pair` to `folder`, as `<short>.today.dxil` and
/// `<short>.switched.dxil`.
///
/// # Errors
///
/// Returns why the folder or a file cannot be written.
fn saved(folder: &Path, pair: &Pair) -> Result<()> {
    std::fs::create_dir_all(folder).with_context(|| format!("making {}", folder.display()))?;
    for (form, program) in [("today", &pair.today.0), ("switched", &pair.switched.0)] {
        let path = folder.join(format!("{}.{form}.dxil", pair.short));
        std::fs::write(&path, &program.finished.container)
            .with_context(|| format!("writing {}", path.display()))?;
    }
    Ok(())
}

/// The card made again after `lost` was lost, on an adapter of `vendor`,
/// once it has had time to settle: while it recovers, the first adapter for
/// speed may be another.
///
/// # Errors
///
/// Returns why the card cannot be had, or that no adapter of `vendor` came
/// back.
fn again(lost: Gpu, vendor: Vendor) -> Result<Gpu> {
    drop(lost);
    for _ in 0..TRIES {
        std::thread::sleep(SETTLE);
        let gpu = Gpu::new().context("the card again")?;
        if gpu.vendor().is_ok_and(|made| made == vendor) {
            return Ok(gpu);
        }
    }
    bail!("the card of vendor {vendor:?} did not come back")
}

/// The views each form of `pair` reads, a line each, for the error stream.
fn reads_told(pair: &Pair) -> String {
    let mut out = format!("{} ({})\n", pair.short, pair.name);
    tell_reads(&mut out, "today", &pair.today.1);
    if pair.switched.1 == pair.today.1 {
        out.push_str("  switched: the same reads\n");
    } else {
        tell_reads(&mut out, "switched", &pair.switched.1);
    }
    out
}

/// Adds to `out` the views `reads` names and those it picks, a line each
/// under the name of the form `form`, and why some view is unseen.
fn tell_reads(out: &mut String, form: &str, reads: &Reads) {
    let place = |table: Option<u32>| {
        table.map_or_else(
            || String::from("the heap"),
            |table| format!("table {table}"),
        )
    };
    if let Some(why) = reads.unseen {
        let _ = writeln!(out, "  {form}: {why}");
    }
    for read in &reads.tables {
        let table = place(read.table);
        let _ = writeln!(out, "  {form}: {table} byte {}: {:?}", read.byte, read.need);
    }
    for read in &reads.picked {
        let table = place(read.table);
        let index = read
            .index
            .map_or_else(String::new, |index| format!(", index {index:?}"));
        let _ = writeln!(
            out,
            "  {form}: picked from {table} past byte {}: {:?}{index}",
            read.byte, read.need
        );
    }
}

/// Whether the check can make the views `pair` reads; why not otherwise.
/// A form reading buffers through their records may bind the directory and
/// the fault list and read the words that place its records, as the check
/// makes the title memory they describe.
///
/// # Errors
///
/// Returns why the check cannot make some view either form reads.
fn bindable(pair: &Pair) -> Result<(), &'static str> {
    for (program, reads) in [&pair.today, &pair.switched] {
        if let Some(why) = reads.unseen {
            return Err(why);
        }
        let needs = reads.tables.iter().map(|read| read.need);
        if needs
            .chain(reads.picked.iter().map(|read| read.need))
            .any(|need| !makes(need))
        {
            return Err(UNMADE);
        }
        let records = reads_records(program);
        let finished = &program.finished;
        if !records
            && (finished.root_srvs.contains(&DIRECTORY_SLOT)
                || finished.root_uavs.contains(&FAULTS_SLOT))
        {
            return Err("title memory reached by address");
        }
        if !finished.structures.is_empty() || !finished.copies.is_empty() {
            return Err("a ray query");
        }
        if !finished.ordered.is_empty() {
            return Err("an ordered view");
        }
        if program.user_words.iter().any(|word| {
            matches!(word.kind, WordKind::Host(host)
                if !(plain_host(host) || records && record_host(host)))
        }) {
            return Err("a host word of title addresses");
        }
    }
    Ok(())
}

/// Whether the check gives the host word `host` of a form reading records
/// a value that means what it does in a run: the copies run's base, a
/// table's place in the image, the fed heap's start and bytes and the
/// image's slots, as its made-up title memory lays them out.
const fn record_host(host: HostWord) -> bool {
    matches!(
        host,
        HostWord::CopiesBase
            | HostWord::TableRecords
            | HostWord::FedStart
            | HostWord::FedLength
            | HostWord::ImageSlots
    )
}

/// Why a program reading a view the check does not make is left out.
const UNMADE: &str = "a kind of view the check does not make";

/// Whether the check gives the host word `host` a value that means what
/// it does in a run: the skews, dispatch counts and folds, all 0 here, and
/// a table's place among the tables' lists, its start, as the check's lists
/// name each slot by itself.
const fn plain_host(host: HostWord) -> bool {
    matches!(
        host,
        HostWord::RootViewSkew
            | HostWord::DispatchThreads
            | HostWord::DispatchFold
            | HostWord::TableList
    )
}

/// How a comparison came out.
enum Outcome {
    /// Both forms left the same bytes.
    Equal,
    /// Both forms left the same bytes, every view written as it was made.
    Untouched,
    /// The forms left different bytes, in the views told.
    Differ(Vec<String>),
    /// Today's form left different bytes in its own runs, in the views
    /// told.
    Uneven(Vec<String>),
    /// Not run, for this reason.
    Left(&'static str),
}

/// What comparing a program's forms on one set of inputs came to.
struct Compared {
    /// The outcome.
    outcome: Outcome,
    /// The lanes each form cut off at a loop's limit.
    cut: [u32; 2],
    /// The pages the forms' first runs reached by address without a copy.
    faults: usize,
    /// Each form's card time, where taken.
    times: Option<[Duration; 2]>,
}

/// Runs today's form of `pair` twice and the switched form once on `gpu`,
/// each on inputs made afresh alike from `views`, and compares what they
/// leave. Where the switched form differs, today's form runs four times
/// more, and a program whose own runs then differ is uneven, as is one
/// whose two forms are one program; what differs is told either way. An
/// equal program whose run leaves every view it writes as the inputs made
/// it is untouched: its inputs never reach a write. The pages each form's
/// first run recorded in the fault list are counted, and where `timing`,
/// each form's card time of a dispatch is taken.
///
/// # Errors
///
/// Returns the card's error, the card then lost.
fn compared(
    gpu: &mut Gpu,
    pair: &Pair,
    views: &Views,
    timing: bool,
) -> ravana_d3d::D3dResult<Compared> {
    let left = |why| Compared {
        outcome: Outcome::Left(why),
        cut: [0; 2],
        faults: 0,
        times: None,
    };
    let Some(today) = made(gpu, &pair.today.0)? else {
        return Ok(left("today's form is not taken by the card"));
    };
    let switched = if pair.same() {
        None
    } else {
        let Some(switched) = made(gpu, &pair.switched.0)? else {
            return Ok(left("the switched form is not taken by the card"));
        };
        Some(switched)
    };
    let other_made = switched.as_ref().unwrap_or(&today);
    let (first, first_faults) = ran_faulting(gpu, &today, views)?;
    let (other, other_faults) = ran_faulting(gpu, other_made, views)?;
    let faults = first_faults
        .iter()
        .chain(&other_faults)
        .filter(|&&page| page != 0)
        .count();
    let cut = [counted(&first, CUT_OFF), counted(&other, CUT_OFF)];
    let given_up = [counted(&first, GIVEN_UP), counted(&other, GIVEN_UP)];
    if given_up.iter().any(|&meetings| meetings > 0) {
        eprintln!(
            "    meetings of a console wave's halves given up: today's form {}, the switched form {}",
            given_up[0], given_up[1]
        );
    }
    let outcome = compared_runs(gpu, (&today, switched.as_ref()), views, (first, other))?;
    let times = if timing {
        let today_time = timed(gpu, &today, views)?;
        let other_time = timed(gpu, other_made, views)?;
        today_time
            .zip(other_time)
            .map(|(today, other)| [today, other])
    } else {
        None
    };
    Ok(Compared {
        outcome,
        cut,
        faults,
        times,
    })
}

/// What a run's events view counts at byte `field` of each program's
/// events, summed: the lanes cut off at a loop's limit at [`CUT_OFF`], the
/// meetings of a console wave's halves given up at [`GIVEN_UP`]; 0 where
/// the run reports no events.
fn counted(written: &[Written], field: u32) -> u32 {
    let at = field as usize;
    written
        .iter()
        .filter(|view| view.view == EVENTS_VIEW)
        .flat_map(|view| {
            view.bytes
                .as_chunks::<{ EVENT_BYTES as usize }>()
                .0
                .iter()
                .filter_map(|event| event.get(at..at + 4))
                .map(|word| u32::from_le_bytes([word[0], word[1], word[2], word[3]]))
        })
        .fold(0, u32::saturating_add)
}

/// The rest of [`compared`] once today's form left `first` and the
/// switched one, `made.1`, or today's again where the forms are one
/// program, left `other`.
///
/// # Errors
///
/// Returns the card's error, the card then lost.
fn compared_runs(
    gpu: &mut Gpu,
    (today, switched): (&views::Made<'_>, Option<&views::Made<'_>>),
    views: &Views,
    (first, other): (Vec<Written>, Vec<Written>),
) -> ravana_d3d::D3dResult<Outcome> {
    let second = ran(gpu, today, views)?;
    if second != first {
        return Ok(Outcome::Uneven(differences(&first, &second)));
    }
    if other == first {
        let untouched = unran(gpu, today, views)? == first;
        return Ok(if untouched {
            Outcome::Untouched
        } else {
            Outcome::Equal
        });
    }
    if switched.is_none() {
        return Ok(Outcome::Uneven(differences(&first, &other)));
    }
    for _ in 0..AGAIN {
        let again = ran(gpu, today, views)?;
        if again != first {
            return Ok(Outcome::Uneven(differences(&first, &again)));
        }
    }
    Ok(Outcome::Differ(differences(&first, &other)))
}

/// Where what `other` left differs from what `today` left: each view that
/// differs, with how many of its dwords do and the first few, the other
/// run's value for today's, and whether it holds the same dwords in
/// another order, as a list appended to by atomics does.
fn differences(today: &[Written], other: &[Written]) -> Vec<String> {
    if today.len() != other.len()
        || today
            .iter()
            .zip(other)
            .any(|(was, now)| was.view != now.view)
    {
        return vec![String::from("the two forms write different views")];
    }
    today
        .iter()
        .zip(other)
        .filter(|(was, now)| was.bytes != now.bytes)
        .map(|(was, now)| {
            let dwords = |bytes: &[u8]| -> Vec<u32> {
                bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|&dword| u32::from_le_bytes(dword))
                    .collect()
            };
            let (before, after) = (dwords(&was.bytes), dwords(&now.bytes));
            let differing: Vec<(usize, u32, u32)> = before
                .iter()
                .zip(&after)
                .enumerate()
                .filter(|(_, (before, after))| before != after)
                .map(|(at, (&before, &after))| (at, before, after))
                .collect();
            let shown: Vec<String> = differing
                .iter()
                .take(SHOWN)
                .map(|(at, before, after)| format!("{at}: {after:#x} for {before:#x}"))
                .collect();
            let (mut was_sorted, mut now_sorted) = (before.clone(), after.clone());
            was_sorted.sort_unstable();
            now_sorted.sort_unstable();
            let order = if was_sorted == now_sorted {
                ", the same dwords in another order"
            } else {
                ""
            };
            format!(
                "{}: {} of {} dwords ({}){order}",
                was.view,
                differing.len(),
                before.len(),
                shown.join(", ")
            )
        })
        .collect()
}

/// `bytes` as a float, for sums and shares.
#[expect(
    clippy::cast_precision_loss,
    reason = "the corpus's bytes stay far below 2^52"
)]
const fn real(bytes: u64) -> f64 {
    bytes as f64
}

/// The share `now` is above `was`, in percent; 0 where `was` is.
fn percent(was: f64, now: f64) -> f64 {
    if was == 0.0 {
        0.0
    } else {
        (now / was - 1.0) * 100.0
    }
}

/// Adds to `out` the translation figures of the programs of the kind
/// `kind` that `totals` counts: how many both forms translate and read
/// records in, each form's DXIL bytes and translation time, all and of
/// those reading records, and how many each form refuses; nothing where
/// none was translated.
fn tell_totals(out: &mut String, kind: &str, totals: &Totals) {
    if totals.programs + totals.refused[0] + totals.refused[1] == 0 {
        return;
    }
    let megabytes = |bytes: u64| real(bytes) / 1e6;
    let seconds = |time: Duration| time.as_secs_f64();
    let _ = writeln!(
        out,
        "  {kind} programs translated both ways {}, {} reading records: DXIL {:.1} MB to {:.1} MB ({:+.1}%), translation {:.1} s to {:.1} s ({:+.1}%); of those reading records {:.1} MB to {:.1} MB ({:+.1}%), {:.1} s to {:.1} s ({:+.1}%)",
        totals.programs,
        totals.records,
        megabytes(totals.bytes[0]),
        megabytes(totals.bytes[1]),
        percent(real(totals.bytes[0]), real(totals.bytes[1])),
        seconds(totals.time[0]),
        seconds(totals.time[1]),
        percent(seconds(totals.time[0]), seconds(totals.time[1])),
        megabytes(totals.records_bytes[0]),
        megabytes(totals.records_bytes[1]),
        percent(real(totals.records_bytes[0]), real(totals.records_bytes[1])),
        seconds(totals.records_time[0]),
        seconds(totals.records_time[1]),
        percent(
            seconds(totals.records_time[0]),
            seconds(totals.records_time[1])
        ),
    );
    let _ = writeln!(
        out,
        "  {kind} programs refused: by today's form {}, by the switched form where today's takes them {}",
        totals.refused[0], totals.refused[1]
    );
}

/// Adds to `out` the card times `timed` holds: each form's sum over the
/// programs timed, how many the switched form is slower in by a tenth or
/// more, and the programs it is slowest against, by short hash.
fn tell_times(out: &mut String, timed: &[(String, [Duration; 2])]) {
    if timed.is_empty() {
        return;
    }
    let sums = [0, 1].map(|form| timed.iter().map(|(_, times)| times[form]).sum::<Duration>());
    let ratio = |times: &[Duration; 2]| {
        let was = times[0].as_secs_f64();
        if was == 0.0 {
            1.0
        } else {
            times[1].as_secs_f64() / was
        }
    };
    let slower = timed
        .iter()
        .filter(|(_, times)| ratio(times) >= 1.1)
        .count();
    let _ = writeln!(
        out,
        "  card time of a dispatch, the median of {TIMED_RUNS}, over {} programs: today's form {:.1} us, the switched form {:.1} us ({:+.1}%); slower by a tenth or more in {slower}",
        timed.len(),
        micros(sums[0]),
        micros(sums[1]),
        percent(sums[0].as_secs_f64(), sums[1].as_secs_f64()),
    );
    let mut ranked: Vec<&(String, [Duration; 2])> = timed.iter().collect();
    ranked.sort_by(|a, b| ratio(&b.1).total_cmp(&ratio(&a.1)));
    for (short, times) in ranked.into_iter().take(SHOWN) {
        let _ = writeln!(
            out,
            "    {short}: {:.1} us to {:.1} us",
            micros(times[0]),
            micros(times[1])
        );
    }
}

/// The report of the switches `named` against today's form, both forms
/// with the settings `base`, each program on `seeds` sets of random inputs
/// where any: how many containers were left out and why, how many forms
/// came out unchanged, equal, different, uneven or lost, and the programs
/// of the last three by short hash and name; how many read records, and
/// those whose runs reached pages without a copy; each kind of program's
/// translation figures; and the card times taken.
fn report(tally: &Tally, (named, base): (&[String], &[String]), seeds: u32) -> String {
    let mut out = String::new();
    let switches = if named.is_empty() {
        String::from("today's form against itself")
    } else {
        named.join(" ")
    };
    let _ = writeln!(out, "compared on the card: {switches}");
    if !base.is_empty() {
        let _ = writeln!(out, "  both forms with {}", base.join(" "));
    }
    if seeds > 0 {
        let _ = writeln!(out, "  each on {seeds} sets of random inputs");
    }
    let run = tally.equal + tally.differ.len() + tally.uneven.len() + tally.lost.len();
    let _ = writeln!(
        out,
        "  run {run}: equal {}, differ {}, uneven {}, lost {}; unchanged {}; run on zeros {}; \
         equal with every view written as made {}",
        tally.equal,
        tally.differ.len(),
        tally.uneven.len(),
        tally.lost.len(),
        tally.unchanged,
        tally.zeros,
        tally.untouched.len()
    );
    let _ = writeln!(
        out,
        "  run reading buffers through records {}; reaching pages without a copy {}",
        tally.recorded,
        tally.faulted.len()
    );
    for (short, name, pages) in tally.faulted.iter().take(NAMED) {
        let _ = writeln!(out, "    {short} {name}: {pages} pages");
    }
    tell_totals(&mut out, "compute", &tally.compute);
    tell_totals(&mut out, "graphics", &tally.graphics);
    tell_times(&mut out, &tally.timed);
    for (why, count) in &tally.left {
        let _ = writeln!(out, "  left out {count}: {why}");
    }
    for (form, list) in [
        ("today's form", &tally.cut_today),
        ("the switched form", &tally.cut_switched),
    ] {
        let lanes: u64 = list.iter().map(|&(_, _, cut)| u64::from(cut)).sum();
        let _ = writeln!(
            out,
            "  {form} cut lanes off at a loop's limit in {} programs, {lanes} lanes",
            list.len()
        );
        for (short, name, cut) in list.iter().take(NAMED) {
            let _ = writeln!(out, "    {short} {name}: {cut} lanes");
        }
    }
    for (outcome, list) in [
        ("equal with every view written as made", &tally.untouched),
        ("differ", &tally.differ),
        ("uneven", &tally.uneven),
        ("lost", &tally.lost),
    ] {
        if !list.is_empty() {
            let _ = writeln!(out, "  {outcome}:");
        }
        for (short, name) in list.iter().take(NAMED) {
            let _ = writeln!(out, "    {short} {name}");
        }
    }
    out
}
