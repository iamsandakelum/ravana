//! `ravana doctor`: read-only checks of the PC and the game dump. Each
//! check reads what it needs of Windows, the cards or the dump into
//! [`Facts`] first, and a pure function words it as a row afterwards, so
//! the real wording can be drawn from a fixture.

use std::fmt::Write as _;
use std::path::Path;

use ravana_core::Config;
use ravana_core::graphics::RtxSeries;
use ravana_core::monitor::Monitor;
use ravana_core::panel::{self, Mark, Piece, Tone};
use ravana_core::sheet::{Row, Sheet};
use ravana_d3d::probe::{self, Adapter, Capabilities, Chip, Vendor};
use ravana_formats::bcpack::{TABLES_FILE, TABLES_SHA256};
use ravana_sys::cpu::{self, CoreLayout, Extension};
use ravana_sys::layer::Facts as LayerFacts;
use ravana_sys::memory::{self, MemoryStatus, Pagefile};
use ravana_sys::os::{self, OsVersion};
use ravana_sys::power::{self, PowerSource};
use ravana_sys::scheduling::{Scheduling, Standing, Switch};
use ravana_title::{dump, identity};
use sha2::{Digest, Sha256};

use crate::radeon::{self, Tested};
use crate::report::Report;
use crate::words;

/// The lowest shader model the translated shaders need, as `(major, minor)`:
/// the model the translator writes.
const MIN_SHADER_MODEL: (u32, u32) = ravana_programs::dxil::container::MODEL;

/// The first Windows 11 build.
const WINDOWS_11_FIRST_BUILD: u32 = 22_000;

/// The memory maps a Linux process may hold below which the game's views
/// and guards may run out: what current distributions set.
const MAP_COUNT_LEAST: u64 = 1_048_576;

/// The PC memory Ravana plans for the game and itself together; less
/// commit left than this and the card's charge is a warning.
const RAM_BUDGET: u64 = 12 << 30;

/// Installed memory below which a warning is given: what Windows reports
/// of a 32 GB machine, after the hardware's own reservations.
const RAM_COMFORTABLE: u64 = 30 << 30;

/// Installed memory below which the game and Windows do not fit together,
/// even with the page file: what Windows reports of a 16 GB machine. In the
/// city the game keeps 10 to 14 GB in memory and has 17 to 18 GB in use.
const RAM_MINIMUM: u64 = 14 << 30;

/// A page file set by hand under this size is too small for the game on a
/// PC of 16 GiB or less, which leans on it.
const PAGEFILE_LEAST: u64 = 16 << 30;

/// A drive with less free than this may not let a page file Windows
/// manages grow as far as the game needs on a PC of 16 GiB or less.
const PAGEFILE_ROOM: u64 = 20 << 30;

/// The mesh shader tier value of tier 1.
const MESH_SHADER_TIER_1: i32 = 10;

/// The resource binding tier that allows directly indexed descriptor heaps.
const RESOURCE_BINDING_TIER_3: i32 = 3;

/// The device name Windows gives a display, before its number.
const DISPLAY_PREFIX: &str = r"\\.\DISPLAY";

/// What the checks read of the PC and the dump, for the rows to word.
#[derive(Debug, Clone)]
struct Facts {
    /// The console imitated, in words.
    console: String,
    /// The installed Windows.
    windows: OsVersion,
    /// The processor's name, when it gives one.
    processor: Option<String>,
    /// How the processor's threads divide into core kinds, or why Windows
    /// could not say.
    cores: Result<CoreLayout, String>,
    /// The instruction sets console code needs that the processor lacks.
    missing: Vec<Extension>,
    /// The AMD-only instruction sets the processor lacks.
    absent: Vec<Extension>,
    /// Memory and commit, or why Windows could not say.
    memory: Result<MemoryStatus, String>,
    /// Whether the PC's memory is of the tier of 16 GiB or less.
    small: bool,
    /// The page files, each with the bytes free on its drive where Windows
    /// tells them; none under the layer.
    pagefiles: Vec<(Pagefile, Option<u64>)>,
    /// Where the PC's power comes from.
    power: PowerSource,
    /// The playback device sound goes to, `None` without one, or why
    /// Windows could not say.
    sound: Result<Option<String>, String>,
    /// The graphics cards in Windows' order of preference, or why they
    /// could not be listed.
    cards: Result<Vec<Adapter>, String>,
    /// The locally unique id of the card the game runs on, as the probe
    /// chooses it; none where it finds no hardware card.
    game_card: Option<u64>,
    /// The displays on the desktop, the main one first.
    monitors: Vec<Monitor>,
    /// Hardware-accelerated GPU scheduling on the card the game runs on,
    /// or Windows' switch alone without one.
    scheduling: Scheduling,
    /// The game.
    game: Game,
    /// Ravana's home, as views show it.
    home: String,
    /// Why Ravana may not write in its home, when it may not.
    home_refused: Option<String>,
    /// The BCPack tables.
    tables: Tables,
    /// What the compatibility layer that runs Windows programs on Linux and
    /// the Linux under it tell of themselves; none on Windows.
    layer: Option<LayerFacts>,
    /// The functions `ravana.exe` imports that the layer leaves
    /// unimplemented, each as `library!function`.
    stubs: Vec<String>,
    /// The pipelines AMD's own driver, as it is now, failed to compile in
    /// two runs, which runs leave out.
    struck: usize,
    /// What the self-test found of the card the game runs on, an AMD
    /// card; none on another card or with the self-test off.
    amd_test: Option<Tested>,
}

/// What the checks found of the game.
#[derive(Debug, Clone)]
enum Game {
    /// No folder holding it was found or named.
    Missing,
    /// A folder that does not hold it.
    Wrong {
        /// The folder, as views show it.
        folder: String,
        /// Where the folder was found or named, in words.
        origin: String,
        /// Why it does not hold the game.
        why: String,
    },
    /// The game.
    Found {
        /// Its folder, as views show it.
        folder: String,
        /// Where the folder was found or named, in words.
        origin: String,
        /// The version its manifest gives.
        version: String,
        /// Its executable's build.
        build: Build,
    },
}

/// What the game's executable is.
#[derive(Debug, Clone)]
enum Build {
    /// A build Ravana knows, in words.
    Known(String),
    /// A build Ravana does not know, by its BLAKE3 hash.
    Unknown(String),
    /// An executable that cannot be read.
    Unread {
        /// Its file name.
        name: String,
        /// Why it cannot be read.
        why: String,
    },
}

/// What the checks found of the BCPack tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tables {
    /// Not imported.
    Missing,
    /// Imported: the tables Ravana knows.
    Known,
    /// Imported, but not the tables Ravana knows.
    Changed,
}

/// Runs every check and returns the report's sheet.
pub(crate) fn run(config: &Config) -> Sheet {
    let facts = probe(config);
    report(&facts).sheet(&context(&facts))
}

/// Reads what the checks need of the PC, the cards and the dump.
fn probe(config: &Config) -> Facts {
    let cards = probe::adapters().map_err(|error| error.to_string());
    let game_card = probe::preferred_card().ok().map(|card| card.luid);
    let scheduling = cards
        .as_deref()
        .ok()
        .and_then(|cards| preferred(cards, game_card))
        .map_or_else(
            || Scheduling::Switch(Switch::read()),
            |(card, _)| Scheduling::read(card.luid),
        );
    let amd_test = cards
        .as_deref()
        .ok()
        .and_then(|cards| preferred(cards, game_card))
        .filter(|(card, _)| card.vendor == Vendor::Amd)
        .and_then(|(card, _)| radeon::run(card.luid));
    Facts {
        console: config.console.name().to_owned(),
        windows: os::version(),
        processor: cpu::brand(),
        cores: cpu::core_layout().map_err(|error| error.to_string()),
        missing: Extension::REQUIRED
            .into_iter()
            .filter(|set| !set.is_supported())
            .collect(),
        absent: Extension::AMD_ONLY
            .into_iter()
            .filter(|set| !set.is_supported())
            .collect(),
        memory: memory::status().map_err(|error| error.to_string()),
        small: memory::tier().small(),
        pagefiles: pagefiles(),
        power: power::source(),
        sound: ravana_sys::audio::default_playback().map_err(|error| error.to_string()),
        cards,
        game_card,
        monitors: probe::monitors(),
        scheduling,
        game: game(config),
        home: words::shown_path(&config.home),
        home_refused: ravana_core::guard::ensure_writable(&config.home, config.game_dir.as_deref())
            .err()
            .map(|error| error.to_string()),
        tables: tables(&config.data_dir().join(TABLES_FILE)),
        layer: ravana_sys::layer::facts(),
        stubs: own_stubs(),
        struck: struck(config),
        amd_test,
    }
}

/// How many pipelines AMD's own driver, as it is now, failed to compile in
/// two runs: those the home's strikes leave out, where they were struck
/// under the driver of the card the game runs on; 0 without strikes.
fn struck(config: &Config) -> usize {
    let Ok(text) = std::fs::read_to_string(ravana_core::struck::file_in(&config.cache_dir()))
    else {
        return 0;
    };
    let struck = ravana_core::struck::Struck::parse(&text);
    let driver = probe::preferred_card()
        .ok()
        .and_then(|card| card.driver)
        .map(|version| version.to_string());
    let current = driver
        .is_some_and(|driver| struck.under.split_whitespace().next() == Some(driver.as_str()));
    if current { struck.left_out_count() } else { 0 }
}

/// The row of pipelines AMD's driver failed to compile in two runs, which
/// runs leave out until the driver changes; none without any.
fn struck_row(struck: usize) -> Option<Row> {
    (struck > 0).then(|| {
        Row::status(
            Mark::Warning,
            "pipelines",
            vec![
                plain(format!(
                    "{struck} left out: AMD's driver failed to compile them in two runs"
                )),
                dot(),
                plain("update the driver"),
            ],
        )
    })
}

/// The page files with the bytes free on their drives; none under the
/// layer, whose Linux pages by rules of its own.
fn pagefiles() -> Vec<(Pagefile, Option<u64>)> {
    if ravana_sys::layer::layered() {
        return Vec::new();
    }
    memory::pagefiles()
        .into_iter()
        .map(|file| {
            let free = memory::volume_free(&file.root);
            (file, free)
        })
        .collect()
}

/// The functions `ravana.exe` imports that the compatibility layer leaves
/// unimplemented; none on Windows, where nothing is looked at.
fn own_stubs() -> Vec<String> {
    if !ravana_sys::layer::layered() {
        return Vec::new();
    }
    ravana_sys::process::module_at(own_stubs as *const () as usize)
        .map_or_else(Vec::new, |(_, base)| {
            ravana_sys::library::unimplemented_imports(base)
        })
}

/// Where the game is, whether its folder holds it, and its build.
fn game(config: &Config) -> Game {
    let Some(folder) = config.game_dir.as_deref() else {
        return Game::Missing;
    };
    let shown = words::shown_path(folder);
    let origin = crate::locate::origin(config);
    match dump::check(folder) {
        Err(why) => Game::Wrong {
            folder: shown,
            origin,
            why: why.to_string(),
        },
        Ok(manifest) => Game::Found {
            folder: shown,
            origin,
            version: manifest.version,
            build: build(&folder.join(&manifest.executable)),
        },
    }
}

/// The build of the executable at `path`, by its BLAKE3 hash.
fn build(path: &Path) -> Build {
    match identity::hash_file(path) {
        Ok(hash) => match identity::identify(&hash) {
            Some(known) => Build::Known(format!("{} {}", known.label, known.version)),
            None => Build::Unknown(hash),
        },
        Err(error) => Build::Unread {
            name: path
                .file_name()
                .map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
            why: error.to_string(),
        },
    }
}

/// Whether the BCPack tables at `path` are imported and unaltered.
fn tables(path: &Path) -> Tables {
    let Ok(bytes) = std::fs::read(path) else {
        return Tables::Missing;
    };
    let digest = Sha256::digest(&bytes)
        .iter()
        .fold(String::new(), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        });
    if digest.eq_ignore_ascii_case(TABLES_SHA256) {
        Tables::Known
    } else {
        Tables::Changed
    }
}

/// The report `facts` make: the system, the graphics, the self-test of an
/// AMD card, the displays, the game and Ravana's home, a block each.
fn report(facts: &Facts) -> Report {
    let mut report = Report::default();
    let mut system = match &facts.layer {
        Some(layer) => vec![
            linux_row(layer),
            layer_processor(facts.processor.as_deref(), layer),
            maps_row(layer.map_count),
        ],
        None => vec![
            windows(&facts.windows),
            processor(facts.processor.as_deref(), &facts.cores),
        ],
    };
    system.extend(stubs_row(&facts.stubs));
    system.extend([extensions(&facts.missing), amd_only(&facts.absent)]);
    let card_budget = facts
        .cards
        .as_deref()
        .ok()
        .and_then(|cards| preferred(cards, facts.game_card))
        .and_then(|(card, _)| card.local_budget);
    system.extend(memory_rows(&facts.memory, card_budget));
    system.extend(pagefile_row(
        facts.small,
        facts.layer.is_some(),
        &facts.pagefiles,
    ));
    system.push(power_row(facts.power));
    system.push(sound_row(&facts.sound));
    report.block(system);
    let scheduling = facts.layer.is_none().then_some(facts.scheduling);
    let mut graphics = graphics_rows(&facts.cards, facts.game_card, scheduling);
    graphics.extend(struck_row(facts.struck));
    report.block(graphics);
    report.block(facts.amd_test.as_ref().map_or_else(Vec::new, radeon::rows));
    report.block(display_rows(&facts.cards, facts.game_card, &facts.monitors));
    report.block(game_rows(&facts.game));
    report.block(vec![
        home_row(&facts.home, facts.home_refused.as_deref()),
        tables_row(facts.tables),
    ]);
    report
}

/// The title's context: the game's build when it is known, and the
/// console imitated.
fn context(facts: &Facts) -> String {
    match &facts.game {
        Game::Found {
            build: Build::Known(build),
            ..
        } => format!("{} · {}", words::build(build), facts.console),
        Game::Found {
            build: Build::Unknown(_),
            ..
        } => format!("unknown build · {}", facts.console),
        Game::Found { .. } | Game::Missing | Game::Wrong { .. } => facts.console.clone(),
    }
}

/// `text`, plain.
fn plain(text: impl Into<String>) -> Piece {
    (Tone::Plain, text.into())
}

/// `text`, quiet.
fn quiet(text: impl Into<String>) -> Piece {
    (Tone::Quiet, text.into())
}

/// The quiet dot between facts on one line.
fn dot() -> Piece {
    quiet(" · ")
}

/// `names`, plain, with the quiet dot between each two.
fn listed<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<Piece> {
    let mut pieces = Vec::new();
    for name in names {
        if !pieces.is_empty() {
            pieces.push(dot());
        }
        pieces.push(plain(name));
    }
    pieces
}

/// `part` of `whole`, from none of it to all of it.
#[expect(
    clippy::cast_precision_loss,
    reason = "byte counts shown on a bar of a few cells"
)]
fn fraction(part: u64, whole: u64) -> f64 {
    if whole == 0 {
        0.0
    } else {
        (part as f64 / whole as f64).clamp(0.0, 1.0)
    }
}

/// The Windows row: its name, version and build, a warning before
/// Windows 11.
fn windows(version: &OsVersion) -> Row {
    let name = panel::clean(format!("{} {}", version.product, version.display_version).trim());
    let mut text = vec![
        plain(name),
        dot(),
        quiet("build "),
        plain(format!("{}.{}", version.build, version.revision)),
    ];
    if version.build >= WINDOWS_11_FIRST_BUILD {
        Row::status(Mark::Done, "windows", text)
    } else {
        text.push(plain(": Ravana is made for Windows 11"));
        Row::status(Mark::Warning, "windows", text)
    }
}

/// The Linux row, under the compatibility layer: the kernel's release and
/// the layer's version, with NVIDIA's kernel driver where it is loaded.
fn linux_row(layer: &LayerFacts) -> Row {
    let system = layer.system.as_deref().unwrap_or("Linux");
    let release = layer.release.as_deref().unwrap_or("of an unknown release");
    let mut text = vec![
        plain(panel::clean(&format!("{system} {release}"))),
        dot(),
        quiet("compatibility layer "),
        plain(panel::clean(
            layer.version.as_deref().unwrap_or("of an unknown version"),
        )),
    ];
    if let Some(driver) = &layer.nvidia {
        text.extend([dot(), quiet("NVIDIA driver "), plain(panel::clean(driver))]);
    }
    Row::status(Mark::Done, "linux", text)
}

/// The processor row under the compatibility layer: its name, its threads
/// placed by Linux, and the fast cores Linux lists on a hybrid processor.
fn layer_processor(name: Option<&str>, layer: &LayerFacts) -> Row {
    let name = name.map_or_else(|| String::from("a processor without a name"), panel::clean);
    let mut text = vec![plain(name), dot(), plain("threads placed by Linux")];
    if let Some(fast) = &layer.fast_cores {
        text.extend([dot(), quiet("fast cores "), plain(panel::clean(fast))]);
    }
    Row::status(Mark::Info, "processor", text)
}

/// The memory maps row under the compatibility layer: how many a Linux
/// process may hold, a warning below [`MAP_COUNT_LEAST`].
fn maps_row(count: Option<u64>) -> Row {
    match count {
        Some(count) if count >= MAP_COUNT_LEAST => Row::status(
            Mark::Done,
            "memory maps",
            vec![plain(format!(
                "{} a process may hold",
                panel::grouped(count)
            ))],
        ),
        Some(count) => Row::status(
            Mark::Warning,
            "memory maps",
            vec![plain(format!(
                "{} a process may hold: the game's memory needs {}; raise vm.max_map_count",
                panel::grouped(count),
                panel::grouped(MAP_COUNT_LEAST)
            ))],
        ),
        None => Row::status(
            Mark::Info,
            "memory maps",
            vec![quiet("Linux does not say how many a process may hold")],
        ),
    }
}

/// The row naming the functions `ravana.exe` imports that the
/// compatibility layer leaves unimplemented, a failure as a call of one
/// ends Ravana; none when there are none.
fn stubs_row(stubs: &[String]) -> Option<Row> {
    if stubs.is_empty() {
        return None;
    }
    let mut text = listed(stubs.iter().map(String::as_str));
    text.push(plain(
        ": the compatibility layer leaves these unimplemented, and a call of one ends Ravana",
    ));
    Some(Row::status(Mark::Failed, "layer", text))
}

/// The processor row: its name, and how its threads divide into core
/// kinds, which decides where the game's busy threads run.
fn processor(name: Option<&str>, cores: &Result<CoreLayout, String>) -> Row {
    let name = name.map_or_else(|| String::from("a processor without a name"), panel::clean);
    let mut text = vec![plain(name), dot()];
    match cores {
        Ok(layout) if layout.is_hybrid() => {
            text.extend([
                plain(format!(
                    "{} performance and {} efficiency threads",
                    layout.performance, layout.efficiency
                )),
                dot(),
                plain("the game's busy threads stay on performance cores"),
            ]);
            Row::status(Mark::Info, "processor", text)
        }
        Ok(layout) => {
            let threads = u64::try_from(layout.logical).unwrap_or(u64::MAX);
            text.push(plain(panel::counted(threads, "thread", "threads")));
            Row::status(Mark::Info, "processor", text)
        }
        Err(why) => {
            text.push(plain(format!("its cores are not known: {why}")));
            Row::status(Mark::Warning, "processor", text)
        }
    }
}

/// The row of the instruction sets console code needs: all present, or
/// the missing ones as a failure.
fn extensions(missing: &[Extension]) -> Row {
    if missing.is_empty() {
        return Row::status(
            Mark::Done,
            "extensions",
            listed(Extension::REQUIRED.iter().map(|set| set.name())),
        );
    }
    let mut text = listed(missing.iter().map(|set| set.name()));
    text.push(plain(" missing: the game's code cannot run without them"));
    Row::status(Mark::Failed, "extensions", text)
}

/// The row of the AMD-only instruction sets: those absent, whose
/// instructions Ravana rewrites in the game's code before it runs.
fn amd_only(absent: &[Extension]) -> Row {
    let text = if absent.is_empty() {
        vec![plain("all present: nothing to patch")]
    } else {
        let mut text = listed(absent.iter().map(|set| set.name()));
        text.push(plain(" absent: Ravana rewrites them before the game runs"));
        text
    };
    Row::status(Mark::Info, "amd-only", text)
}

/// The memory and commit gauges: memory in use of what is installed, a
/// warning or failure when too little is installed, and commit in use of
/// its limit, a warning when less is left than the game needs: the PC
/// memory Ravana plans for it and itself, and the card's charge, as much
/// commit as the card memory Windows grants the game, `card_budget`, as
/// Windows keeps a backing store of every allocation on the card in the
/// commit, though it takes no RAM.
fn memory_rows(memory: &Result<MemoryStatus, String>, card_budget: Option<u64>) -> Vec<Row> {
    let figures = match memory {
        Ok(figures) => figures,
        Err(why) => {
            return vec![Row::status(
                Mark::Warning,
                "memory",
                vec![plain(format!("not known: {why}"))],
            )];
        }
    };
    let gib = panel::gib;
    let total = figures.total_physical;
    let used = total.saturating_sub(figures.available_physical);
    let mut text = vec![
        plain(format!("{} of {} GiB", gib(used), gib(total))),
        quiet(" in use"),
        dot(),
        plain(format!("{} GiB free", gib(figures.available_physical))),
    ];
    let mark = if total >= RAM_COMFORTABLE {
        Mark::Done
    } else if total >= RAM_MINIMUM {
        text.push(plain(": under 32 GB, Windows pages parts of the game out"));
        Mark::Warning
    } else {
        text.push(plain(": the game and Windows need 16 GB or more"));
        Mark::Failed
    };
    let limit = figures.commit_limit;
    let left = figures.commit_available;
    let taken = limit.saturating_sub(left);
    let mut commit = vec![
        plain(format!("{} of {} GiB", gib(taken), gib(limit))),
        dot(),
        plain(format!("{} GiB left", gib(left))),
    ];
    let card = card_budget.unwrap_or(0);
    let commit_mark = if left >= RAM_BUDGET.saturating_add(card) {
        Mark::Done
    } else {
        let need = if card > 0 {
            format!(
                ": the game may stop: it needs {} GiB, and {} more for its card's memory",
                gib(RAM_BUDGET),
                gib(card)
            )
        } else {
            format!(": the game may stop: it needs {} GiB", gib(RAM_BUDGET))
        };
        commit.push(plain(need));
        Mark::Warning
    };
    vec![
        Row::gauge(mark, "memory", fraction(used, total), text),
        Row::gauge(commit_mark, "commit", fraction(taken, limit), commit),
    ]
}

/// The page file row, on Windows: on any PC a warning for one set by hand
/// that starts below the most it may grow to, as Windows refuses memory
/// while it grows one, which stops the game; and on a PC of 16 GiB or
/// less, which leans on it, a warning for none, for those set by hand
/// under 16 GB in all with none Windows manages, and for those Windows
/// manages on drives with under 20 GB free; none otherwise on larger PCs,
/// and none under the `layered` Linux.
fn pagefile_row(small: bool, layered: bool, files: &[(Pagefile, Option<u64>)]) -> Option<Row> {
    let gib = panel::gib;
    if layered {
        return None;
    }
    if let Some((initial, most)) = files.iter().find_map(|(file, _)| {
        file.initial
            .zip(file.most)
            .filter(|&(initial, most)| initial < most)
    }) {
        return Some(Row::status(
            Mark::Warning,
            "page file",
            vec![
                plain(format!(
                    "{} GiB set by hand, growing to {} GiB",
                    gib(initial),
                    gib(most)
                )),
                plain(format!(
                    ": Windows refuses memory while it grows one, which stops the game; set \
                     its initial size to {} GiB",
                    gib(most)
                )),
            ],
        ));
    }
    if !small {
        return None;
    }
    let managed: Vec<(&str, Option<u64>)> = files
        .iter()
        .filter(|(file, _)| file.most.is_none())
        .map(|(file, free)| (file.root.as_str(), *free))
        .collect();
    let fixed: u64 = files.iter().filter_map(|(file, _)| file.most).sum();
    let roomy = managed
        .iter()
        .find(|(_, free)| free.is_none_or(|free| free >= PAGEFILE_ROOM));
    let row = |mark, text| Some(Row::status(mark, "page file", text));
    if files.is_empty() {
        return row(
            Mark::Warning,
            vec![plain(
                "none: with 16 GB of memory the game stops once its memory runs out; let \
                 Windows manage a page file",
            )],
        );
    }
    if fixed >= PAGEFILE_LEAST {
        return row(
            Mark::Done,
            vec![plain(format!("{} GiB set by hand", gib(fixed)))],
        );
    }
    match (roomy, managed.first()) {
        (Some(&(root, free)), _) => {
            let mut text = vec![plain(format!("managed by Windows on {root}"))];
            if let Some(free) = free {
                text.extend([dot(), plain(format!("{} GiB free", gib(free)))]);
            }
            row(Mark::Done, text)
        }
        (None, Some(&(root, free))) => row(
            Mark::Warning,
            vec![
                plain(format!("managed by Windows on {root}")),
                dot(),
                plain(format!("{} GiB free", gib(free.unwrap_or(0)))),
                plain(": it may not grow as far as the game needs; free 20 GB or more there"),
            ],
        ),
        (None, None) => row(
            Mark::Warning,
            vec![
                plain(format!("{} GiB set by hand", gib(fixed))),
                plain(
                    ": with 16 GB of memory the game needs 16 GB or more; let Windows manage \
                     its size",
                ),
            ],
        ),
    }
}

/// The power row: mains, or a battery that slows the PC down.
fn power_row(source: PowerSource) -> Row {
    match source {
        PowerSource::Mains => Row::status(Mark::Done, "power", vec![plain("on mains power")]),
        PowerSource::Battery => Row::status(
            Mark::Warning,
            "power",
            vec![plain(
                "on battery: the processor and the card slow down; on mains power they run at \
                 full speed",
            )],
        ),
        PowerSource::Unknown => Row::status(
            Mark::Info,
            "power",
            vec![quiet("Windows does not say where its power comes from")],
        ),
    }
}

/// The sound row: the playback device the game's sound goes to; without
/// one the game waits for ever at its story load.
fn sound_row(sound: &Result<Option<String>, String>) -> Row {
    match sound {
        Ok(Some(name)) if !name.trim().is_empty() => {
            Row::status(Mark::Done, "sound", vec![plain(panel::clean(name))])
        }
        Ok(Some(_)) => Row::status(Mark::Done, "sound", vec![plain("a playback device is on")]),
        Ok(None) => Row::status(
            Mark::Failed,
            "sound",
            vec![plain(
                "no sound device: the game stops at its story load; turn one on in Windows' \
                 Sound settings, a virtual one will do",
            )],
        ),
        Err(why) => Row::status(
            Mark::Info,
            "sound",
            vec![quiet(format!(
                "Windows could not say which device plays: {why}"
            ))],
        ),
    }
}

/// The card the game runs on, `game` by its id, where it is listed and
/// made a device, with what the device supports; else the first card in
/// Windows' order of preference that made one.
fn preferred(cards: &[Adapter], game: Option<u64>) -> Option<(&Adapter, &Capabilities)> {
    let made = || {
        cards.iter().filter_map(|card| {
            card.capabilities
                .as_ref()
                .map(|capabilities| (card, capabilities))
        })
    };
    made()
        .find(|(card, _)| Some(card.luid) == game)
        .or_else(|| made().next())
}

/// A card in words: its name, its memory and its driver.
fn card_text(card: &Adapter) -> Vec<Piece> {
    let name = panel::clean(&card.name);
    let mut text = vec![
        plain(name.clone()),
        dot(),
        plain(panel::bytes(card.dedicated_video_memory)),
    ];
    if let Some(version) = card.driver {
        text.extend([
            dot(),
            quiet("driver "),
            plain(words::driver(&name, version)),
        ]);
    }
    text
}

/// The graphics rows: the card the game runs on, `game` by its id as
/// [`preferred`] finds it, warned of when its driver is older than the
/// oldest Ravana is known to work with, an AMD card as one in testing, the
/// other cards, what the card's device supports against what Ravana needs,
/// and hardware-accelerated GPU scheduling on it. Software cards are left
/// out.
fn graphics_rows(
    cards: &Result<Vec<Adapter>, String>,
    game: Option<u64>,
    scheduling: Option<Scheduling>,
) -> Vec<Row> {
    let cards = match cards {
        Ok(cards) => cards,
        Err(why) => {
            return vec![
                Row::status(
                    Mark::Failed,
                    "cards",
                    vec![plain(format!("not listed: {why}"))],
                ),
                scheduling_row(scheduling, false),
            ];
        }
    };
    let chosen = preferred(cards, game);
    let mut rows = vec![match chosen {
        Some((card, _)) if card.vendor == Vendor::Nvidia => match card.driver {
            Some(version) if words::driver_too_old(&card.name, version) => {
                let mut text = card_text(card);
                text.push(plain(format!(
                    ": update the driver to {} or newer",
                    words::NVIDIA_LEAST
                )));
                Row::status(Mark::Warning, "card", text)
            }
            _ => Row::status(Mark::Done, "card", card_text(card)),
        },
        Some((card, _)) if card.vendor == Vendor::Amd => amd_card_row(card),
        Some((card, _)) => {
            let mut text = card_text(card);
            text.push(plain(": only NVIDIA cards are tested so far"));
            Row::status(Mark::Warning, "card", text)
        }
        None => Row::status(
            Mark::Failed,
            "card",
            vec![plain(
                "none makes a Direct3D 12 device at feature level 12.0",
            )],
        ),
    }];
    let chosen_card = chosen.map(|(card, _)| card.preference);
    rows.extend(
        cards
            .iter()
            .filter(|card| !card.software && Some(card.preference) != chosen_card)
            .map(|card| Row::status(Mark::Info, "other card", card_text(card))),
    );
    if let Some((card, capabilities)) = chosen {
        rows.extend(shader_rows(capabilities));
        rows.extend(budget_row(card));
    }
    let frames = chosen.is_some_and(|(card, _)| RtxSeries::of_name(&card.name).makes_frames());
    rows.push(scheduling_row(scheduling, frames));
    rows
}

/// The card row of an AMD card, its chip and RDNA generation named where
/// its device id or name tells them: one in testing, or failed for an RDNA
/// 1 card, which has no mesh shaders.
fn amd_card_row(card: &Adapter) -> Row {
    let chip = Chip::of(card.device_id, &card.name);
    let mut text = card_text(card);
    text.extend([
        dot(),
        plain(chip.map_or_else(|| String::from("chip unknown"), |chip| chip.to_string())),
    ]);
    if chip.is_some_and(|chip| chip.rdna < 2) {
        text.push(plain(
            ": RDNA 1 has no mesh shaders, which the world is drawn with: RX 6000 or newer",
        ));
        return Row::status(Mark::Failed, "card", text);
    }
    text.push(plain(": AMD cards are in testing, RX 6000 or newer"));
    Row::status(Mark::Warning, "card", text)
}

/// The scheduling row: Windows' hardware-accelerated GPU scheduling, as
/// [`windows_scheduling_row`] words it; under the compatibility layer,
/// with no Windows scheduling to tell (`None`), the card's Linux driver's.
fn scheduling_row(scheduling: Option<Scheduling>, frames: bool) -> Row {
    match scheduling {
        Some(scheduling) => windows_scheduling_row(scheduling, frames),
        None => Row::status(
            Mark::Info,
            "scheduling",
            vec![plain("the card's work is scheduled by its Linux driver")],
        ),
    }
}

/// What the card's device supports against what the translated shaders
/// need: the shader model, mesh shaders, the binding tier, and the lanes
/// of a wave.
fn shader_rows(capabilities: &Capabilities) -> [Row; 4] {
    let (major, minor) = capabilities.shader_model;
    let (least_major, least_minor) = MIN_SHADER_MODEL;
    let shaders = if (u32::from(major), u32::from(minor)) >= MIN_SHADER_MODEL {
        Row::status(
            Mark::Done,
            "shaders",
            vec![
                plain(format!("model {major}.{minor}")),
                dot(),
                plain(format!(
                    "the translated shaders need {least_major}.{least_minor}"
                )),
            ],
        )
    } else {
        Row::status(
            Mark::Failed,
            "shaders",
            vec![plain(format!(
                "model {major}.{minor}: the translated shaders need {least_major}.{least_minor}"
            ))],
        )
    };
    let tier = capabilities.mesh_shader_tier;
    let mesh = if tier >= MESH_SHADER_TIER_1 {
        Row::status(
            Mark::Done,
            "mesh",
            vec![
                plain(format!("tier {}", tier / MESH_SHADER_TIER_1)),
                dot(),
                plain("the world is drawn with mesh shaders"),
            ],
        )
    } else {
        Row::status(
            Mark::Failed,
            "mesh",
            vec![plain("none: the world is drawn with mesh shaders")],
        )
    };
    let binding = capabilities.resource_binding_tier;
    let binding = if binding >= RESOURCE_BINDING_TIER_3 {
        Row::status(
            Mark::Done,
            "binding",
            vec![
                plain(format!("tier {binding}")),
                dot(),
                plain("directly indexed descriptor heaps need it"),
            ],
        )
    } else {
        Row::status(
            Mark::Failed,
            "binding",
            vec![plain(format!(
                "tier {binding}: directly indexed descriptor heaps need tier 3"
            ))],
        )
    };
    let (least, most) = (capabilities.wave_lanes_min, capabilities.wave_lanes_max);
    let lanes = if least == most {
        format!("{least} lanes")
    } else {
        format!("{least} to {most} lanes")
    };
    let whole = if most >= 64 {
        "programs written for 64 lanes run whole"
    } else {
        "programs written for 64 lanes are lowered"
    };
    let waves = Row::status(Mark::Info, "waves", vec![plain(lanes), dot(), plain(whole)]);
    [shaders, mesh, binding, waves]
}

/// The budget row: the card memory Windows grants one program of what the
/// card has, when it says.
fn budget_row(card: &Adapter) -> Option<Row> {
    let budget = card.local_budget?;
    Some(Row::status(
        Mark::Info,
        "budget",
        vec![
            plain(format!(
                "{} of {} GiB",
                panel::gib(budget),
                panel::gib(card.dedicated_video_memory)
            )),
            quiet(" granted to one program"),
            dot(),
            plain("Ravana keeps the game within it"),
        ],
    ))
}

/// Windows' scheduling row: hardware-accelerated GPU scheduling on the card
/// the game runs on as its driver reports it, or as Windows' switch alone says
/// where the driver does not. Off, it is a warning where the card makes
/// DLSS's frames (`frames`), which need it, with how to turn it on, and
/// elsewhere AMD's advice for its frame generation; a switch turned since
/// the PC started is a restart to come, a warning there too; a switch set
/// before the PC started that Windows did not follow is told as such; a
/// card or driver without it, or the switch not set, is told as it is.
fn windows_scheduling_row(scheduling: Scheduling, frames: bool) -> Row {
    let needed = if frames { Mark::Warning } else { Mark::Info };
    let dlss = if frames {
        ", and DLSS Frame Generation needs it"
    } else {
        ""
    };
    let (mark, text) = match scheduling {
        Scheduling::Supported {
            on: true,
            switch: Standing::Agrees,
            ..
        }
        | Scheduling::Switch(Switch::On) => (
            Mark::Done,
            String::from("hardware-accelerated GPU scheduling on"),
        ),
        Scheduling::Supported {
            on: true,
            switch: Standing::Unheeded,
            ..
        } => (
            Mark::Done,
            String::from(
                "hardware-accelerated GPU scheduling on, though turned off in Windows Settings",
            ),
        ),
        Scheduling::Supported {
            on: true,
            switch: Standing::Restart,
            ..
        } => (
            needed,
            format!("on until the PC restarts: it was turned off{dlss}"),
        ),
        Scheduling::Supported {
            on: false,
            switch: Standing::Restart,
            ..
        } => (
            needed,
            format!("off until the PC restarts, which turns it on{dlss}"),
        ),
        Scheduling::Supported {
            on: false,
            switch: Standing::Unheeded,
            ..
        } => (
            needed,
            format!(
                "off though turned on in Windows Settings: Windows kept it off when the PC \
                 started{dlss}"
            ),
        ),
        Scheduling::Supported {
            on: false,
            switch: Standing::Agrees,
            ..
        }
        | Scheduling::Switch(Switch::Off) => (
            needed,
            if frames {
                format!(
                    "hardware-accelerated GPU scheduling off: DLSS Frame Generation needs it · {}",
                    words::SCHEDULING_ON
                )
            } else {
                String::from(
                    "hardware-accelerated GPU scheduling off: AMD advises it on for FSR Frame \
                     Generation",
                )
            },
        ),
        Scheduling::Unsupported => (
            Mark::Info,
            String::from("not supported by this card or its driver"),
        ),
        Scheduling::Switch(Switch::Unset) => (
            Mark::Info,
            String::from("not set: Windows' default for this driver applies"),
        ),
    };
    Row::status(mark, "scheduling", vec![plain(text)])
}

/// The display rows: each display on the desktop with who it is, its
/// desktop's mode, its native size, the modes it lists and the card that
/// drives it, each followed by the path its frames take from the card the
/// game runs on, `game` by its id as [`preferred`] finds it.
fn display_rows(
    cards: &Result<Vec<Adapter>, String>,
    game: Option<u64>,
    monitors: &[Monitor],
) -> Vec<Row> {
    let cards = cards.as_deref().unwrap_or_default();
    let game = preferred(cards, game).map(|(card, _)| card);
    let mut rows = Vec::new();
    for monitor in monitors {
        let driver = cards.iter().find(|card| card.luid == monitor.adapter);
        rows.push(display_row(monitor, monitors, driver));
        if let Some(game) = game {
            rows.push(path_row(monitor, game, monitors.len() > 1));
        }
    }
    rows
}

/// The number Windows gives the display `device`, such as 1 for the
/// first display's device name.
fn display_number(device: &str) -> Option<&str> {
    let head = device.get(..DISPLAY_PREFIX.len())?;
    let number = device.get(DISPLAY_PREFIX.len()..)?;
    (head.eq_ignore_ascii_case(DISPLAY_PREFIX)
        && !number.is_empty()
        && number.bytes().all(|digit| digit.is_ascii_digit()))
    .then_some(number)
}

/// A display's row, named by the number Windows gives it now: who it is
/// across starts as `ravana.toml` keeps it beside the other `monitors`
/// connected, its desktop's mode, its native size, how many modes it
/// lists, and `driver`, the card that drives it.
fn display_row(monitor: &Monitor, monitors: &[Monitor], driver: Option<&Adapter>) -> Row {
    let name = display_number(&monitor.device).map_or_else(
        || String::from("display"),
        |number| format!("display {number}"),
    );
    let desktop = monitor.desktop();
    let mut mode = format!("{}x{}", desktop.width, desktop.height);
    if desktop.hertz > 0 {
        let _ = write!(mode, " @ {} Hz", desktop.hertz);
    }
    let mut text = vec![
        plain(panel::clean(&monitor.kept(monitors).to_string())),
        dot(),
        plain(mode),
    ];
    if let Some(native) = monitor.native {
        text.extend([
            dot(),
            quiet("native "),
            plain(format!("{}x{}", native.width, native.height)),
        ]);
    }
    match monitor.modes.len() {
        0 => {}
        1 => text.extend([dot(), plain("1 mode")]),
        count => text.extend([dot(), plain(format!("{count} modes"))]),
    }
    if let Some(card) = driver {
        text.extend([dot(), quiet("on the "), plain(panel::clean(&card.name))]);
    }
    Row::status(Mark::Info, &name, text)
}

/// The path row of `monitor`: whether `game`, the card the game runs on,
/// drives it, so that frames go straight to it. Where another card drives
/// it, the PC's own panel is handed to `game` in Ravana's full screen by
/// Advanced Optimus, which another display attached, when `others`, may
/// keep from happening; a monitor's connector is wired to the other card, which
/// is a warning.
fn path_row(monitor: &Monitor, game: &Adapter, others: bool) -> Row {
    let card = panel::clean(&game.name);
    if monitor.adapter == game.luid {
        Row::status(
            Mark::Done,
            "path",
            vec![plain(
                "the card the game runs on drives it: frames go straight to it",
            )],
        )
    } else if monitor.id.built_in {
        let mut words = format!(
            "another card drives it at the desktop: in Ravana's full screen, Advanced Optimus \
             hands it to the {card}"
        );
        if others {
            words.push_str(", though another display attached may keep it from doing so");
        }
        Row::status(Mark::Info, "path", vec![plain(words)])
    } else {
        Row::status(
            Mark::Warning,
            "path",
            vec![plain(format!(
                "its connector is wired to another card: Windows copies each frame across and \
                 composes it, with no variable refresh and a little more delay; a connector wired \
                 to the {card} drives it directly"
            ))],
        )
    }
}

/// The game's rows: its folder, where it was found and that it is only
/// read, its manifest and its build; a failure when no folder holds it.
fn game_rows(game: &Game) -> Vec<Row> {
    match game {
        Game::Missing => vec![Row::status(
            Mark::Failed,
            "game",
            vec![plain(format!("none found: {}", words::FIX))],
        )],
        Game::Wrong {
            folder,
            origin,
            why,
        } => vec![Row::status(
            Mark::Failed,
            "game",
            vec![
                plain(folder.as_str()),
                dot(),
                plain(origin.as_str()),
                dot(),
                plain(why.as_str()),
            ],
        )],
        Game::Found {
            folder,
            origin,
            version,
            build,
        } => vec![
            Row::status(
                Mark::Done,
                "game",
                vec![
                    plain(folder.as_str()),
                    dot(),
                    plain(origin.as_str()),
                    dot(),
                    plain("only read, never written"),
                ],
            ),
            Row::status(
                Mark::Done,
                "manifest",
                vec![
                    plain("the supported game"),
                    dot(),
                    quiet("version "),
                    plain(version.as_str()),
                ],
            ),
            build_row(build),
        ],
    }
}

/// The build row: a build Ravana knows, one it does not, whose patches
/// stay off, or an executable that cannot be read.
fn build_row(build: &Build) -> Row {
    match build {
        Build::Known(build) => Row::status(Mark::Done, "build", vec![plain(build.as_str())]),
        Build::Unknown(hash) => Row::status(
            Mark::Warning,
            "build",
            vec![
                plain("unknown: build-specific patches stay off"),
                dot(),
                quiet(format!("BLAKE3 {hash}")),
            ],
        ),
        Build::Unread { name, why } => Row::status(
            Mark::Failed,
            "build",
            vec![plain(format!("{name} cannot be read: {why}"))],
        ),
    }
}

/// The home row: Ravana's home and what goes there, or why Ravana may not
/// write in it.
fn home_row(home: &str, refused: Option<&str>) -> Row {
    match refused {
        None => Row::status(
            Mark::Done,
            "home",
            vec![plain(home), dot(), plain("caches, saves and logs go here")],
        ),
        Some(why) => Row::status(Mark::Failed, "home", vec![plain(home), dot(), plain(why)]),
    }
}

/// The BCPack row: the tables imported and checked, missing, or changed,
/// with the import of a copy one has where they are not right.
fn tables_row(tables: Tables) -> Row {
    match tables {
        Tables::Known => Row::status(
            Mark::Done,
            "BCPack",
            vec![plain("tables imported and checked")],
        ),
        Tables::Missing => Row::status(
            Mark::Warning,
            "BCPack",
            vec![
                plain("not imported: streamed textures need the tables"),
                dot(),
                plain("ravana get bcpack FILE imports a copy you have"),
            ],
        ),
        Tables::Changed => Row::status(
            Mark::Failed,
            "BCPack",
            vec![plain(
                "not the tables Ravana knows: ravana get bcpack FILE replaces them with a copy \
                 you have",
            )],
        ),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use ravana_core::monitor::{Mode, Monitor, MonitorId};
    use ravana_core::panel::{Mark, PLAIN, Tone, stray_glyphs};
    use ravana_core::sheet::{Row, Sheet};
    use ravana_d3d::probe::{Adapter, Capabilities, DriverVersion, Output, Vendor};
    use ravana_programs::probes::Check;
    use ravana_sys::cpu::{CoreLayout, Extension};
    use ravana_sys::memory::{MemoryStatus, Pagefile};
    use ravana_sys::os::OsVersion;
    use ravana_sys::power::PowerSource;
    use ravana_sys::scheduling::{Scheduling, Standing, Switch};

    use super::{Build, Facts, Game, LayerFacts, Tables, context, memory_rows, report};
    use crate::radeon::{Outcome, Tested};

    /// Bytes in a gibibyte.
    const GIB: f64 = 1_073_741_824.0;

    /// The LUID the made-up cards' first takes, the rest following in
    /// Windows' order of preference.
    const FIRST_LUID: u64 = 0xA000;

    /// The sizes the README's PC's panel lists, each at three rates.
    const PANEL_SIZES: [(u32, u32); 14] = [
        (2560, 1600),
        (2560, 1440),
        (2048, 1536),
        (2048, 1280),
        (1920, 1200),
        (1920, 1080),
        (1680, 1050),
        (1600, 1200),
        (1600, 900),
        (1440, 900),
        (1366, 768),
        (1280, 1024),
        (1280, 800),
        (1280, 720),
    ];

    /// `gib` gibibytes in bytes.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "test figures"
    )]
    fn gib(gib: f64) -> u64 {
        (gib * GIB) as u64
    }

    /// What the RTX 5070 Laptop GPU's device supports.
    fn capabilities() -> Capabilities {
        Capabilities {
            shader_model: (6, 8),
            wave_ops: true,
            wave_lanes_min: 32,
            wave_lanes_max: 32,
            mesh_shader_tier: 10,
            raytracing_tier: 11,
            resource_binding_tier: 3,
            tiled_resources_tier: 4,
            enhanced_barriers: true,
            gpu_upload_heap: true,
            existing_heap_from_file_mapping: true,
            existing_heap_from_address_range: true,
            uma: false,
            typed_uav_loads: true,
            int64_ops: true,
            native_16_bit: true,
            barycentrics: true,
            atomic_int64_typed: true,
            atomic_int64_heap: true,
            relaxed_format_casting: true,
            max_view_heap: 1_000_000,
            max_sampler_heap: 2_048,
            aniso_point_mip: true,
        }
    }

    /// A card at `preference` named `name`, with `memory` bytes of its own
    /// and `driver`, a device when `device`, and the displays `outputs`.
    fn card(
        preference: u32,
        name: &str,
        vendor: Vendor,
        memory: u64,
        driver: [u16; 4],
        device: bool,
        outputs: Vec<Output>,
    ) -> Adapter {
        Adapter {
            preference,
            name: String::from(name),
            vendor,
            luid: FIRST_LUID + u64::from(preference),
            device_id: 0,
            dedicated_video_memory: memory,
            shared_system_memory: gib(15.8),
            software: vendor == Vendor::Microsoft,
            driver: Some(DriverVersion(driver)),
            local_budget: device.then(|| gib(7.0)),
            outputs,
            capabilities: device.then(capabilities),
        }
    }

    /// The README's PC's own display, as DXGI lists it.
    fn display() -> Output {
        Output {
            device_name: String::from(r"\\.\DISPLAY1"),
            attached_to_desktop: true,
            width: 2560,
            height: 1600,
        }
    }

    /// The README's PC's cards: the RTX 5070 Laptop GPU, the processor's
    /// own graphics driving its own display at the desktop, and the
    /// software card.
    fn cards() -> Vec<Adapter> {
        vec![
            card(
                0,
                "NVIDIA GeForce RTX 5070 Laptop GPU",
                Vendor::Nvidia,
                gib(7.7),
                [32, 0, 16, 2147],
                true,
                Vec::new(),
            ),
            card(
                1,
                "Intel(R) UHD Graphics",
                Vendor::Intel,
                128 << 20,
                [32, 0, 101, 7076],
                true,
                vec![display()],
            ),
            card(
                2,
                "Microsoft Basic Render Driver",
                Vendor::Microsoft,
                0,
                [10, 0, 26_100, 10_068],
                false,
                Vec::new(),
            ),
        ]
    }

    /// A made-up monitor with the identity `id`, called `device` in this
    /// start, driven by the card of preference `card`, at `size` and
    /// `hertz`, listing each of `sizes` at that rate, 120 and 60 Hz.
    fn monitor(
        id: MonitorId,
        device: &str,
        card: u32,
        (size, hertz): ((u32, u32), u32),
        sizes: &[(u32, u32)],
    ) -> Monitor {
        let modes: Vec<Mode> = sizes
            .iter()
            .flat_map(|&(width, height)| {
                [hertz, 120, 60].map(|hertz| Mode {
                    width,
                    height,
                    hertz,
                })
            })
            .collect();
        Monitor {
            id,
            device: String::from(device),
            adapter: FIRST_LUID + u64::from(card),
            place: (0, 0),
            size,
            primary: true,
            refresh: (hertz, 1),
            native: modes.first().copied(),
            modes,
            vrr: Some((48, hertz)),
        }
    }

    /// The README's PC's own panel, which the processor's graphics drive
    /// at the desktop.
    fn panel() -> Monitor {
        monitor(
            MonitorId::new("NE160QDM-NZC", "BOE0CFB", "", None, "4&10a&0&UID1", true),
            r"\\.\DISPLAY1",
            1,
            ((2560, 1600), 240),
            &PANEL_SIZES,
        )
    }

    /// Hardware-accelerated GPU scheduling supported, on or not, its switch
    /// standing against it as `switch`.
    const fn supported(on: bool, switch: Standing) -> Scheduling {
        Scheduling::Supported {
            on,
            by_default: false,
            switch,
        }
    }

    /// The README's PC: its cards and display, hardware-accelerated GPU
    /// scheduling on as its RTX card reports it, the game found beside
    /// ravana.exe and the BCPack tables imported.
    fn fixture() -> Facts {
        Facts {
            console: String::from("Xbox Series X"),
            windows: OsVersion {
                product: String::from("Windows 11 Pro"),
                display_version: String::from("26H2"),
                build: 26_300,
                revision: 10_075,
            },
            processor: Some(String::from("Intel(R) Core(TM) i9-14900HX")),
            cores: Ok(CoreLayout {
                logical: 32,
                performance: 16,
                efficiency: 16,
            }),
            missing: Vec::new(),
            absent: Extension::AMD_ONLY.to_vec(),
            memory: Ok(MemoryStatus {
                total_physical: gib(31.6),
                available_physical: gib(14.3),
                commit_limit: gib(67.6),
                commit_available: gib(39.2),
            }),
            small: false,
            pagefiles: Vec::new(),
            power: PowerSource::Mains,
            sound: Ok(Some(String::from("Speakers (Realtek(R) Audio)"))),
            cards: Ok(cards()),
            game_card: Some(FIRST_LUID),
            monitors: vec![panel()],
            scheduling: supported(true, Standing::Agrees),
            game: Game::Found {
                folder: String::from(r"D:\Games\MyDump"),
                origin: String::from("the folder ravana.exe is in"),
                version: String::from("1.0.2.1"),
                build: Build::Known(String::from("Xbox Series retail (master) 1.0.2.1")),
            },
            home: String::from(r"%LOCALAPPDATA%\Ravana"),
            home_refused: None,
            tables: Tables::Known,
            layer: None,
            stubs: Vec::new(),
            struck: 0,
            amd_test: None,
        }
    }

    /// What a Linux PC under the compatibility layer tells, the maps
    /// limit `map_count`.
    fn linux(map_count: Option<u64>) -> LayerFacts {
        LayerFacts {
            version: Some(String::from("10.0")),
            build: Some(String::from("layer-10.0")),
            system: Some(String::from("Linux")),
            release: Some(String::from("6.18.2-arch1-1")),
            map_count,
            sync_device: true,
            fast_cores: Some(String::from("0-15")),
            profile: Some(String::from("performance")),
            governor: Some(String::from("powersave")),
            preference: Some(String::from("balance_performance")),
            nvidia: Some(String::from("590.44.01")),
        }
    }

    /// Under the compatibility layer the Linux row takes the Windows row's
    /// place, the processor is placed by Linux even where Windows' calls
    /// tell no cores, the maps limit warns below a million, a function the
    /// layer leaves unimplemented fails, and scheduling is the Linux
    /// driver's.
    #[test]
    fn words_linux_rows() {
        let mut facts = fixture();
        facts.layer = Some(linux(Some(1_048_576)));
        facts.cores = Err(String::from("not supported"));
        assert!(row(&facts, "windows").is_none());
        let (mark, text) = row(&facts, "linux").unwrap();
        assert_eq!(mark, Mark::Done);
        assert!(text.contains("Linux 6.18.2-arch1-1"), "{text}");
        assert!(text.contains("compatibility layer 10.0"), "{text}");
        assert!(text.contains("NVIDIA driver 590.44.01"), "{text}");
        let (mark, text) = row(&facts, "processor").unwrap();
        assert_eq!(mark, Mark::Info);
        assert!(text.contains("threads placed by Linux"), "{text}");
        assert!(text.contains("fast cores 0-15"), "{text}");
        let (mark, text) = row(&facts, "memory maps").unwrap();
        assert_eq!(mark, Mark::Done, "{text}");
        assert!(row(&facts, "layer").is_none());
        let (mark, text) = row(&facts, "scheduling").unwrap();
        assert_eq!(mark, Mark::Info);
        assert!(text.contains("Linux driver"), "{text}");
        facts.layer = Some(linux(Some(65_530)));
        facts.stubs = vec![String::from("kernel32.dll!GetProcessDefaultCpuSets")];
        let (mark, text) = row(&facts, "memory maps").unwrap();
        assert_eq!(mark, Mark::Warning);
        assert!(text.contains("vm.max_map_count"), "{text}");
        let (mark, text) = row(&facts, "layer").unwrap();
        assert_eq!(mark, Mark::Failed);
        assert!(text.contains("GetProcessDefaultCpuSets"), "{text}");
        let windows = fixture();
        assert!(row(&windows, "linux").is_none());
        assert!(row(&windows, "windows").is_some());
        assert!(row(&windows, "memory maps").is_none());
    }

    /// The lines of the report `facts` make, for scripts.
    fn lines(facts: &Facts) -> Vec<String> {
        report(facts).sheet("").lines()
    }

    /// The mark and the text of the row named `name` in the report `facts`
    /// make.
    fn row(facts: &Facts, name: &str) -> Option<(Mark, String)> {
        lines(facts)
            .iter()
            .find(|line| {
                line.chars()
                    .skip(2)
                    .collect::<String>()
                    .starts_with(&format!("{name} "))
            })
            .map(|line| {
                let mark = match line.chars().next() {
                    Some('√') => Mark::Done,
                    Some('»') => Mark::Info,
                    Some('!') => Mark::Warning,
                    Some('×') => Mark::Failed,
                    _ => Mark::Waiting,
                };
                (mark, line.chars().skip(14).collect())
            })
    }

    /// The commit left must hold the PC memory planned for the game and its
    /// card's charge together: 15 GiB left beside a card granting 7 GiB is
    /// short, and says the card's part, where 20 GiB is not.
    #[test]
    fn commit_left_counts_the_cards_charge() {
        let with_left = |left: f64| {
            let memory = Ok(MemoryStatus {
                total_physical: gib(31.6),
                available_physical: gib(14.3),
                commit_limit: gib(67.6),
                commit_available: gib(left),
            });
            match memory_rows(&memory, Some(gib(7.0))).get(1) {
                Some(Row::Status { mark, text, .. }) => (
                    *mark,
                    text.iter()
                        .map(|(_, words)| words.as_str())
                        .collect::<String>(),
                ),
                other => panic!("{other:?}"),
            }
        };
        let (mark, text) = with_left(15.0);
        assert_eq!(mark, Mark::Warning);
        assert!(
            text.ends_with(
                ": the game may stop: it needs 12.0 GiB, and 7.0 more for its card's memory"
            ),
            "{text}"
        );
        assert_eq!(with_left(20.0).0, Mark::Done);
        assert_eq!(
            row(&fixture(), "commit").map(|(mark, _)| mark),
            Some(Mark::Done)
        );
    }

    /// On a PC of 16 GiB or less the page file row warns of none, of those
    /// set by hand under 16 GB, and of one Windows manages on a drive with
    /// under 20 GB free; larger PCs and Linux show no such row.
    #[test]
    fn warns_of_a_small_page_file_on_small_pcs() {
        let managed = |root: &str, free: f64| {
            (
                Pagefile {
                    root: String::from(root),
                    initial: None,
                    most: None,
                },
                Some(gib(free)),
            )
        };
        let fixed = |root: &str, most: f64| {
            (
                Pagefile {
                    root: String::from(root),
                    initial: Some(gib(most)),
                    most: Some(gib(most)),
                },
                Some(gib(200.0)),
            )
        };
        let mut facts = fixture();
        facts.small = true;
        let with = |facts: &mut Facts, files| {
            facts.pagefiles = files;
            row(facts, "page file")
        };
        let done = with(&mut facts, vec![managed(r"C:\", 120.0)]).unwrap();
        assert_eq!(done.0, Mark::Done, "{}", done.1);
        assert!(done.1.contains(r"managed by Windows on C:\"), "{}", done.1);
        let full = with(&mut facts, vec![managed(r"C:\", 12.0)]).unwrap();
        assert_eq!(full.0, Mark::Warning, "{}", full.1);
        assert!(full.1.contains("12.0 GiB free"), "{}", full.1);
        let either = vec![managed(r"C:\", 12.0), managed(r"D:\", 80.0)];
        assert_eq!(with(&mut facts, either).map(|row| row.0), Some(Mark::Done));
        let small = with(&mut facts, vec![fixed(r"C:\", 8.0)]).unwrap();
        assert_eq!(small.0, Mark::Warning, "{}", small.1);
        assert!(small.1.contains("8.0 GiB set by hand"), "{}", small.1);
        let large = vec![fixed(r"C:\", 8.0), fixed(r"D:\", 8.0)];
        assert_eq!(with(&mut facts, large).map(|row| row.0), Some(Mark::Done));
        let none = with(&mut facts, Vec::new()).unwrap();
        assert_eq!(none.0, Mark::Warning, "{}", none.1);
        facts.small = false;
        assert_eq!(with(&mut facts, Vec::new()), None);
        facts.small = true;
        facts.layer = Some(linux(None));
        assert_eq!(with(&mut facts, Vec::new()), None);
    }

    /// On any PC a page file set by hand that starts below the most it may
    /// grow to warns, naming both sizes and the initial size to set; one
    /// set to a single size, and one Windows manages, do not on a larger
    /// PC, and Linux shows no such row.
    #[test]
    fn warns_of_a_page_file_that_must_grow() {
        let growing = (
            Pagefile {
                root: String::from(r"C:\"),
                initial: Some(gib(32.0)),
                most: Some(gib(48.0)),
            },
            Some(gib(200.0)),
        );
        let mut facts = fixture();
        facts.small = false;
        facts.pagefiles = vec![growing.clone()];
        let (mark, text) = row(&facts, "page file").unwrap();
        assert_eq!(mark, Mark::Warning, "{text}");
        assert!(
            text.contains("32.0 GiB set by hand, growing to 48.0 GiB"),
            "{text}"
        );
        assert!(text.contains("set its initial size to 48.0 GiB"), "{text}");
        let mut fixed = growing.clone();
        fixed.0.initial = Some(gib(48.0));
        facts.pagefiles = vec![fixed];
        assert_eq!(row(&facts, "page file"), None);
        facts.layer = Some(linux(None));
        facts.pagefiles = vec![growing];
        assert_eq!(row(&facts, "page file"), None);
    }

    /// Tables missing warn and tables that are not the ones Ravana knows
    /// fail, each naming the import of a copy one has; an NVIDIA driver
    /// older than the oldest Ravana is known to work with warns with the
    /// release to update to, and the README's PC's does not.
    #[test]
    fn words_tables_and_old_drivers() {
        let mut missing = fixture();
        missing.tables = Tables::Missing;
        let (mark, text) = row(&missing, "BCPack").unwrap();
        assert_eq!(mark, Mark::Warning);
        assert_eq!(
            text,
            "not imported: streamed textures need the tables · ravana get bcpack FILE imports \
             a copy you have"
        );
        let mut changed = fixture();
        changed.tables = Tables::Changed;
        let (mark, text) = row(&changed, "BCPack").unwrap();
        assert_eq!(mark, Mark::Failed);
        assert_eq!(
            text,
            "not the tables Ravana knows: ravana get bcpack FILE replaces them with a copy you \
             have"
        );
        let mut old = fixture();
        if let Some(card) = old.cards.as_mut().ok().and_then(|cards| cards.first_mut()) {
            card.driver = Some(DriverVersion([32, 0, 16, 1714]));
        }
        let (mark, text) = row(&old, "card").unwrap();
        assert_eq!(mark, Mark::Warning);
        assert!(
            text.contains("driver 617.14: update the driver to 621.47 or newer"),
            "{text}"
        );
        assert_eq!(
            row(&fixture(), "card").map(|(mark, _)| mark),
            Some(Mark::Done)
        );
    }

    /// The rows word the facts: memory in use of what is installed on a
    /// bar filled as far, an NVIDIA driver's release, the software card
    /// left out, no game a failure, and too little memory and commit, a
    /// battery and missing tables warnings.
    #[test]
    fn words_rows() {
        let facts = fixture();
        assert_eq!(
            row(&facts, "memory"),
            Some((
                Mark::Done,
                String::from("17.3 of 31.6 GiB in use · 14.3 GiB free")
            ))
        );
        match memory_rows(&facts.memory, Some(gib(7.0))).first() {
            Some(Row::Status {
                bar: Some((fraction, tone)),
                ..
            }) => {
                assert!((fraction - 17.3 / 31.6).abs() < 0.001, "{fraction}");
                assert_eq!(*tone, Tone::Done);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            row(&facts, "card"),
            Some((
                Mark::Done,
                String::from("NVIDIA GeForce RTX 5070 Laptop GPU · 7.7 GiB · driver 621.47")
            ))
        );
        let shown = lines(&facts);
        assert!(!shown.iter().any(|line| line.contains("Basic Render")));
        assert_eq!(
            shown
                .iter()
                .filter(|line| line.starts_with("» other card"))
                .count(),
            1
        );
        let marked = shown
            .iter()
            .filter(|line| {
                line.chars().nth(1) == Some(' ')
                    && line
                        .chars()
                        .next()
                        .is_some_and(|mark| "√»!×".contains(mark))
            })
            .count();
        assert_eq!(marked, 23);
        let mut lost = fixture();
        lost.game = Game::Missing;
        lost.tables = Tables::Missing;
        lost.power = PowerSource::Battery;
        lost.memory = Ok(MemoryStatus {
            total_physical: gib(23.6),
            available_physical: gib(8.0),
            commit_limit: gib(30.0),
            commit_available: gib(3.0),
        });
        let (mark, text) = row(&lost, "game").unwrap();
        assert_eq!(mark, Mark::Failed);
        assert!(text.starts_with("none found: put ravana.exe in the game's folder"));
        assert_eq!(row(&lost, "manifest"), None);
        assert_eq!(
            row(&lost, "BCPack").map(|(mark, _)| mark),
            Some(Mark::Warning)
        );
        assert_eq!(
            row(&lost, "power").map(|(mark, _)| mark),
            Some(Mark::Warning)
        );
        assert_eq!(
            row(&lost, "memory").map(|(mark, _)| mark),
            Some(Mark::Warning)
        );
        assert_eq!(
            row(&lost, "commit").map(|(mark, _)| mark),
            Some(Mark::Warning)
        );
        assert_eq!(report(&lost).worst(), Mark::Failed);
        assert_eq!(context(&lost), "Xbox Series X");
        assert_eq!(context(&facts), "1.0.2.1 · Xbox Series X");
        let sheet = report(&lost).sheet(&context(&lost));
        assert_eq!(
            sheet.lines().last().map(String::as_str),
            Some("21 checks · 4 warnings · 1 failure  the failures keep Ravana from running")
        );
        assert!(
            sheet
                .lines()
                .iter()
                .all(|line| !line.contains("the title") && !line.contains("7952987A"))
        );
    }

    /// Pipelines AMD's driver failed to compile in two runs are a warning
    /// asking for a driver update; none, no row.
    #[test]
    fn tells_pipelines_struck_twice() {
        let mut facts = fixture();
        assert_eq!(row(&facts, "pipelines"), None);
        facts.struck = 3;
        assert_eq!(
            row(&facts, "pipelines"),
            Some((
                Mark::Warning,
                String::from(
                    "3 left out: AMD's driver failed to compile them in two runs · update the driver"
                )
            ))
        );
    }

    /// An AMD card is told as one in testing, RX 6000 or newer, with its
    /// chip and RDNA generation by its device id, or by its name where a
    /// Vulkan driver names the chip, or as unknown; its waves of 32 to 64
    /// lanes run programs written for 64 lanes whole. An RDNA 1 card, with
    /// no mesh shaders, fails.
    #[test]
    fn tells_an_amd_card_in_testing() {
        let amd = |name: &str, device_id: u32| {
            let mut facts = fixture();
            if let Ok(cards) = facts.cards.as_mut() {
                cards[0].name = String::from(name);
                cards[0].vendor = Vendor::Amd;
                cards[0].device_id = device_id;
                cards[0].driver = Some(DriverVersion([32, 0, 21_045, 29_003]));
                if let Some(capabilities) = cards[0].capabilities.as_mut() {
                    (capabilities.wave_lanes_min, capabilities.wave_lanes_max) = (32, 64);
                }
            }
            facts
        };
        let facts = amd("AMD Radeon RX 7900 XTX", 0x744C);
        let (mark, text) = row(&facts, "card").unwrap();
        assert_eq!(mark, Mark::Warning);
        assert!(
            text.ends_with(" · RDNA 3, Navi 31: AMD cards are in testing, RX 6000 or newer"),
            "{text}"
        );
        let (_, waves) = row(&facts, "waves").unwrap();
        assert_eq!(
            waves,
            "32 to 64 lanes · programs written for 64 lanes run whole"
        );
        let (_, named) = row(&amd("AMD Radeon RX 6600 XT (ABCD NAVI23)", 0), "card").unwrap();
        assert!(named.contains(" · RDNA 2, Navi 23: "), "{named}");
        let (mark, unknown) = row(&amd("AMD Radeon Graphics", 0x15BF), "card").unwrap();
        assert_eq!(mark, Mark::Warning);
        assert!(unknown.contains(" · chip unknown: "), "{unknown}");
        let (mark, old) = row(&amd("AMD Radeon RX 5700 XT", 0x731F), "card").unwrap();
        assert_eq!(mark, Mark::Failed);
        assert!(
            old.ends_with(
                " · RDNA 1, Navi 10: RDNA 1 has no mesh shaders, which the world is drawn with: RX 6000 or newer"
            ),
            "{old}"
        );
    }

    /// An AMD card's self-test makes a block of its own after the graphics
    /// and before the displays, its rows counted among the checks; with no
    /// self-test, as on another card, there is none.
    #[test]
    fn tells_the_self_test_of_an_amd_card() {
        let mut facts = fixture();
        let plain = lines(&facts);
        assert!(plain.iter().all(|line| !line.contains("wave sizes")));
        facts.amd_test = Some(Tested {
            waves: Err(String::from("no device")),
            checks: vec![(Check::Floats, Outcome::Held)],
        });
        let (mark, sizes) = row(&facts, "wave sizes").unwrap();
        assert_eq!(mark, Mark::Warning);
        assert_eq!(sizes, "not measured: no device");
        let (mark, floats) = row(&facts, "floats").unwrap();
        assert_eq!(mark, Mark::Done);
        assert_eq!(
            floats,
            "zeros' order, fractions and medians as the console's"
        );
        let tested = lines(&facts);
        let at = |name: &str| {
            tested
                .iter()
                .position(|line| line.chars().skip(2).collect::<String>().starts_with(name))
                .unwrap()
        };
        assert!(at("scheduling") < at("wave sizes"));
        assert!(at("floats") < at("display 1"));
        let sheet = report(&facts).sheet("");
        assert_eq!(sheet.worst(), Mark::Warning);
    }

    /// Hardware-accelerated GPU scheduling reads on, as the README's PC's
    /// RTX card reports it, and so where its switch was turned off before
    /// the PC started and Windows kept it on. Off on that card, which makes
    /// DLSS's frames, it is a warning saying how to turn it on, as when the
    /// driver does not say and the switch alone is off; turned either way
    /// since the PC started, a restart to come and a warning too; turned on
    /// before the PC started and kept off, a warning saying so; a card or
    /// driver without it, or the switch alone not set, is information.
    #[test]
    fn words_scheduling() {
        let mut facts = fixture();
        let mut read = |scheduling| {
            facts.scheduling = scheduling;
            row(&facts, "scheduling").unwrap()
        };
        let on = (
            Mark::Done,
            String::from("hardware-accelerated GPU scheduling on"),
        );
        assert_eq!(read(supported(true, Standing::Agrees)), on);
        assert_eq!(read(Scheduling::Switch(Switch::On)), on);
        assert_eq!(
            read(supported(true, Standing::Unheeded)),
            (
                Mark::Done,
                String::from(
                    "hardware-accelerated GPU scheduling on, though turned off in Windows Settings"
                )
            )
        );
        let off = (
            Mark::Warning,
            String::from(
                "hardware-accelerated GPU scheduling off: DLSS Frame Generation needs it · turn \
                 it on in Windows Settings > System > Display > Graphics, then restart the PC",
            ),
        );
        assert_eq!(read(supported(false, Standing::Agrees)), off);
        assert_eq!(read(Scheduling::Switch(Switch::Off)), off);
        assert_eq!(
            read(supported(false, Standing::Restart)),
            (
                Mark::Warning,
                String::from(
                    "off until the PC restarts, which turns it on, and DLSS Frame Generation \
                     needs it"
                )
            )
        );
        assert_eq!(
            read(supported(true, Standing::Restart)),
            (
                Mark::Warning,
                String::from(
                    "on until the PC restarts: it was turned off, and DLSS Frame Generation \
                     needs it"
                )
            )
        );
        assert_eq!(
            read(supported(false, Standing::Unheeded)),
            (
                Mark::Warning,
                String::from(
                    "off though turned on in Windows Settings: Windows kept it off when the PC \
                     started, and DLSS Frame Generation needs it"
                )
            )
        );
        assert_eq!(
            read(Scheduling::Unsupported),
            (
                Mark::Info,
                String::from("not supported by this card or its driver")
            )
        );
        assert_eq!(
            read(Scheduling::Switch(Switch::Unset)),
            (
                Mark::Info,
                String::from("not set: Windows' default for this driver applies")
            )
        );
    }

    /// On an AMD card, which makes none of DLSS's frames,
    /// hardware-accelerated GPU scheduling off is information with AMD's
    /// advice, and so is a restart to come; without cards listed it reads
    /// as on a card that makes none.
    #[test]
    fn words_scheduling_on_other_cards() {
        let mut amd = fixture();
        if let Ok(cards) = amd.cards.as_mut() {
            cards[0].name = String::from("AMD Radeon RX 7900 XTX");
            cards[0].vendor = Vendor::Amd;
        }
        amd.scheduling = supported(false, Standing::Agrees);
        assert_eq!(
            row(&amd, "scheduling"),
            Some((
                Mark::Info,
                String::from(
                    "hardware-accelerated GPU scheduling off: AMD advises it on for FSR Frame \
                     Generation"
                )
            ))
        );
        amd.scheduling = supported(false, Standing::Restart);
        assert_eq!(
            row(&amd, "scheduling"),
            Some((
                Mark::Info,
                String::from("off until the PC restarts, which turns it on")
            ))
        );
        let mut unlisted = fixture();
        unlisted.cards = Err(String::from("no factory"));
        unlisted.scheduling = Scheduling::Switch(Switch::Off);
        assert_eq!(
            row(&unlisted, "scheduling").map(|(mark, _)| mark),
            Some(Mark::Info)
        );
    }

    /// The card the game runs on is the one the probe chooses, by its id,
    /// though Windows ranks another first: with the processor's own
    /// graphics chosen it is the card the rows tell of, the RTX card one of
    /// the others, and scheduling off is no warning there, as it makes none
    /// of DLSS's frames. A chosen card that is not listed, or none chosen,
    /// leaves the first card that made a device.
    #[test]
    fn tells_of_the_card_the_game_runs_on() {
        let mut facts = fixture();
        facts.game_card = Some(FIRST_LUID + 1);
        facts.scheduling = supported(false, Standing::Agrees);
        let (mark, text) = row(&facts, "card").unwrap();
        assert_eq!(mark, Mark::Warning);
        assert!(text.starts_with("Intel"), "{text}");
        let (_, other) = row(&facts, "other card").unwrap();
        assert!(
            other.starts_with("NVIDIA GeForce RTX 5070 Laptop GPU"),
            "{other}"
        );
        assert_eq!(
            row(&facts, "scheduling").map(|(mark, _)| mark),
            Some(Mark::Info)
        );
        for game_card in [Some(FIRST_LUID + 7), None] {
            facts.game_card = game_card;
            let (_, text) = row(&facts, "card").unwrap();
            assert!(
                text.starts_with("NVIDIA GeForce RTX 5070 Laptop GPU"),
                "{game_card:?} {text}"
            );
        }
    }

    /// Each display gets a row with who it is, its modes and the card that
    /// drives it, then its path: straight from the card the game runs on,
    /// the panel another card drives handed over in full screen, which
    /// another display may keep from happening, and a warning for a
    /// monitor whose connector is wired to the other card.
    #[test]
    fn lists_each_monitor_with_its_card() {
        let mut studio = monitor(
            MonitorId::new("Studio 27", "ABC1234", "A1B2C3D4", None, "", false),
            r"\\.\DISPLAY3",
            0,
            ((3440, 1440), 100),
            &[(3440, 1440), (2560, 1440)],
        );
        studio.place = (2560, 0);
        studio.primary = false;
        let mut desk = monitor(
            MonitorId::new("Desk 24", "DEF5678", "", None, "5&20b&0&UID7", false),
            r"\\.\DISPLAY4",
            1,
            ((1920, 1080), 75),
            &[(1920, 1080)],
        );
        desk.place = (-1920, 0);
        desk.primary = false;
        desk.native = None;
        let mut facts = fixture();
        facts.monitors = vec![panel(), studio, desk];
        assert_eq!(
            row(&facts, "display 3"),
            Some((
                Mark::Info,
                String::from(
                    "Studio 27 (ABC1234#A1B2C3D4) · 3440x1440 @ 100 Hz · native 3440x1440 · \
                     6 modes · on the NVIDIA GeForce RTX 5070 Laptop GPU"
                )
            ))
        );
        assert_eq!(
            row(&facts, "display 4"),
            Some((
                Mark::Info,
                String::from(
                    "Desk 24 (DEF5678@5&20b&0&UID7) · 1920x1080 @ 75 Hz · 3 modes · on the \
                     Intel(R) UHD Graphics"
                )
            ))
        );
        let shown = lines(&facts);
        let paths: Vec<&str> = shown
            .iter()
            .filter(|line| {
                line.chars()
                    .skip(2)
                    .collect::<String>()
                    .starts_with("path ")
            })
            .map(String::as_str)
            .collect();
        assert_eq!(paths.len(), 3, "{shown:#?}");
        assert!(paths[0].starts_with("» path"), "{}", paths[0]);
        assert!(paths[0].ends_with(
            "hands it to the NVIDIA GeForce RTX 5070 Laptop GPU, though another display \
             attached may keep it from doing so"
        ));
        assert!(paths[1].starts_with("√ path"), "{}", paths[1]);
        assert!(paths[1].ends_with("drives it: frames go straight to it"));
        assert!(paths[2].starts_with("! path"), "{}", paths[2]);
        assert!(paths[2].contains("its connector is wired to another card"));
        assert_eq!(report(&facts).worst(), Mark::Warning);
    }

    /// The README shows the doctor's sheet of its reference PC exactly as
    /// it is drawn, 80 columns wide and without colour.
    #[test]
    fn readme_shows_the_doctor() {
        let facts = fixture();
        let block = report(&facts)
            .sheet(&context(&facts))
            .framed(81, &PLAIN)
            .join("\n");
        let readme = include_str!("../../../README.md").replace("\r\n", "\n");
        assert!(
            readme.contains(&block),
            "README.md should show the doctor as drawn:\n{block}"
        );
    }

    /// The doctor's and the report's sources draw only glyphs of the
    /// rounded set.
    #[test]
    fn draws_only_safe_glyphs() {
        for source in [include_str!("doctor.rs"), include_str!("report.rs")] {
            assert_eq!(stray_glyphs(source), Vec::<char>::new());
        }
        let facts = fixture();
        for line in report(&facts).sheet(&context(&facts)).framed(81, &PLAIN) {
            assert_eq!(stray_glyphs(&line), Vec::<char>::new(), "{line}");
        }
    }

    /// The doctor's sheets of the reference PC, of one without the game or
    /// the tables, and of one with hardware-accelerated GPU scheduling off,
    /// for the guard over every view.
    pub(crate) fn samples() -> Vec<Sheet> {
        let facts = fixture();
        let mut lost = fixture();
        lost.game = Game::Missing;
        lost.tables = Tables::Missing;
        let mut unscheduled = fixture();
        unscheduled.scheduling = supported(false, Standing::Agrees);
        vec![
            report(&facts).sheet(&context(&facts)),
            report(&lost).sheet(&context(&lost)),
            report(&unscheduled).sheet(&context(&unscheduled)),
        ]
    }
}
