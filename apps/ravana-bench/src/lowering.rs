//! The translation over the corpus. Each container whose program the front
//! end takes is translated for this machine's card, every PC program made
//! goes through the validator, and its size is counted by stage; the
//! programs the ladder gives on a rung past the plain emission are counted
//! by rung, and noted for the exact forms work when it is asked for. A
//! pixel program that patches its exports and translates is translated
//! again with every target taking 16-bit floats, as targets of 16 bits a
//! channel or fewer take them, and that form validated and counted apart.
//! The programs reading their user data at rows the driver cannot know are
//! counted by stage, and the translations of the vertex, mesh and pixel
//! programs kept, without their bytes, for their pipelines to be laid out;
//! a mesh program the validator finds past the output cap is kept whole,
//! with its container, for its pairs to be translated as the runtime takes
//! them.
//! Every lowered program's bytes are folded into one digest, so two runs
//! show whether a change moved any program's bytes, and the first programs
//! refused are named by their short hashes. Where `RAVANA_BENCH_DIGESTS`
//! names a file, each program's own digest is kept by its short hash too,
//! so two runs name the programs whose bytes moved. The reference's shader cache,
//! when its folder is named, gives the sizes of the programs it holds, by
//! stage.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::path::Path;

use crate::exact::{Found, Wanted};
use crate::unread::Capped;
use ravana_d3d::sign_dxil;
use ravana_graphics::descriptor::handles::{Layout, layout_for};
use ravana_graphics::pipeline::root::{Visibility, layout};
use ravana_graphics::views::{ViewLimit, WHOLE};
use ravana_programs::container::Container as ProgramContainer;
use ravana_programs::emit::binding::{HostWord, WordKind, split_first};
use ravana_programs::emit::console_signature::ConsoleSignatures;
use ravana_programs::emit::ladder::Rung;
use ravana_programs::emit::named::{WaterSwitches, patch_water};
use ravana_programs::emit::switches::{
    address_run, buffer_handles, buffer_records, image_records, images_need, ladder_switches,
    lower_switches,
};
use ravana_programs::emit::translate::{HostProgram, Options, TranslateError, translate_ranked};
use ravana_programs::lower::options::float_forms::{FRACT, LEGACY, MAX_MIN, MED3, ZERO_SIGN};
use ravana_programs::lower::options::{HostFacts, LowerModes};
use ravana_programs::lower::{LowerInput, lower_program};
use ravana_programs::native::{self, ColourExport, ColourExports, Stage, StageIo};
use ravana_programs::prepare::prepare;

/// The float forms an NVIDIA card's operations stand for.
const NVIDIA: u32 = MAX_MIN | LEGACY | MED3 | ZERO_SIGN;

/// The most lanes an NVIDIA card's waves have.
const NVIDIA_WAVE: u32 = 32;

/// The float forms an RDNA card's operations stand for.
const RDNA: u32 = MAX_MIN | LEGACY | MED3 | FRACT;

/// The most lanes an RDNA card's waves have.
const RDNA_WAVE: u32 = 64;

/// The RDNA generation an RDNA card is told of: 2, an RX 6000 card's.
const RDNA_GENERATION: u8 = 2;

/// Whether translations are told of an RDNA card, its waves of up to 64
/// lanes and its float forms, as `--rdna` asks, rather than of this
/// machine's NVIDIA one.
static RDNA_CARD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Has every later translation told of an RDNA card, its waves of up to 64
/// lanes and the float forms of its operations, as an AMD card's game run
/// tells them.
pub(crate) fn tell_rdna() {
    RDNA_CARD.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Whether translations are told that the card runs under the
/// compatibility layer that runs Windows programs on Linux, as `--layer`
/// asks.
static LAYERED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Has every later translation told that the card runs under the
/// compatibility layer, as a game run there tells it.
pub(crate) fn tell_layer() {
    LAYERED.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// The null slot of a view heap on a card that caps its heaps at a million
/// views, as NVIDIA's do.
const CAPPED_NULL: u32 = 999_999;

/// The views of a game run's copies run, as the address map makes it
/// unless told otherwise.
pub(crate) const ADDRESS_RUN: u32 = 16_384;

/// Whether translations are told the view heap a capped card's game run
/// has, its null slot and the title slots it keeps, as `--capped` asks,
/// rather than none.
static CAPPED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether translations on that heap also report the views they pick past
/// the title slots a smaller mirror would show, as `--reports` asks, as a
/// game run's do with `RAVANA_PAST_READS=1`.
static REPORTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether translations on that heap also report their events, as
/// `--events` asks, as a game run's do with `RAVANA_SHADER_EVENTS=1`.
static EVENTS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Has every later translation told the view heap of a capped card, as
/// the game's own on this machine are, reporting the views it picks past
/// the title slots a smaller mirror would show where `reports`, and its
/// events where `events`.
pub(crate) fn tell_capped(reports: bool, events: bool) {
    CAPPED.store(true, std::sync::atomic::Ordering::Relaxed);
    REPORTED.store(reports, std::sync::atomic::Ordering::Relaxed);
    EVENTS.store(events, std::sync::atomic::Ordering::Relaxed);
}

/// How many of the validator's refusals the report keeps.
const KEPT: usize = 6;

/// How many refusal reasons the report lists, the commonest first.
const LISTED: usize = 16;

/// The variable naming the file each program's own digest is listed in.
pub(crate) const DIGESTS: &str = "RAVANA_BENCH_DIGESTS";

/// The validator's message for mesh outputs past its 32 KiB.
const PAST_CAP: &str = "vertex plus primitive output size is greater than 32768";

/// The magic of the reference's shader cache entries.
const CACHED: &[u8; 4] = b"VSH1";

/// The stages of the reference's cache entries, by their number there.
const CACHED_STAGES: [&str; 8] = ["ls", "hs", "es", "gs", "vs", "ps", "ms", "cs"];

/// What lowering the corpus came to, per worker and then in all.
#[derive(Debug, Default)]
pub(crate) struct Lowered {
    /// Programs lowered, by stage: each one's size.
    sizes: BTreeMap<&'static str, Vec<u64>>,
    /// Each lowered program's dwords of a root signature as the host lays
    /// it out alone, and the constant buffers of its tables' entries it
    /// reads as root constant views.
    roots: Vec<(u32, u32)>,
    /// Programs lowered reading their user data at rows the driver cannot
    /// know, by stage, with the user words they read so, the host's zero
    /// left out.
    hidden: BTreeMap<&'static str, [u64; 2]>,
    /// Programs the lowering refused, by reason.
    refused: BTreeMap<&'static str, u64>,
    /// The short hashes of the first programs refused, with the reason.
    refused_named: Vec<(String, &'static str)>,
    /// Every lowered program's container folded by exclusive or, each the
    /// first 16 bytes of the BLAKE3 of its own container and the one it was
    /// lowered from: alike only where every program lowered to the same
    /// bytes, in whatever order the workers took them.
    digest: [u8; 16],
    /// Programs lowered with a form some lane may see differ from the
    /// console's, by why.
    inexact: BTreeMap<&'static str, u64>,
    /// Programs lowered on a rung of the ladder past the plain one, by the
    /// rung's name.
    rungs: BTreeMap<&'static str, u64>,
    /// Programs the front end could not prepare, by why.
    unprepared: BTreeMap<String, u64>,
    /// Programs the lowering panicked on.
    panics: u64,
    /// Programs the validator passed.
    valid: u64,
    /// Programs the validator refused.
    invalid: u64,
    /// The first of its refusals.
    messages: Vec<String>,
    /// Programs no validator could check.
    unchecked: u64,
    /// Programs the validator refused only for mesh outputs past its
    /// 32 KiB, which the drivers take.
    capped: u64,
    /// Named programs given the light-writer patch, the tile-append and
    /// the local-to-plain rewrites, and of them those that lower patched.
    water: [u64; 4],
    /// Pixel programs translated again with every target taking 16-bit
    /// floats: lowered, refused or not prepared, validator passes and
    /// fails.
    halves: [u64; 4],
    /// Those refused or not prepared, by why.
    halves_refused: BTreeMap<String, u64>,
    /// What the exact forms work follows, when asked for.
    pub(crate) exact: Found,
    /// Each lowered program's short hash and its own digest, as the fold
    /// takes it, in hex, with its size in bytes and the rung that gave it,
    /// where `RAVANA_BENCH_DIGESTS` asks for them.
    pub(crate) digests: Vec<(String, String, usize, &'static str)>,
    /// The translations of the vertex, mesh and pixel programs, by the
    /// digests their containers' `HASH` parts hold, without their programs'
    /// bytes, for the pipelines they make to be laid out.
    pub(crate) kept: HashMap<[u8; 16], HostProgram>,
    /// The mesh programs the validator found past the output cap, by the
    /// digests their containers' `HASH` parts hold, with their containers
    /// and translations, for their pairs to be translated without what
    /// their pixel programs never read.
    pub(crate) meshes: BTreeMap<[u8; 16], Capped>,
}

impl Lowered {
    /// Adds another worker's findings.
    pub(crate) fn merge(&mut self, other: Self) {
        for (stage, sizes) in other.sizes {
            self.sizes.entry(stage).or_default().extend(sizes);
        }
        self.roots.extend(other.roots);
        for (stage, counts) in other.hidden {
            let sums = self.hidden.entry(stage).or_default();
            for (sum, count) in sums.iter_mut().zip(counts) {
                *sum += count;
            }
        }
        for (reason, count) in other.refused {
            *self.refused.entry(reason).or_default() += count;
        }
        self.refused_named.extend(other.refused_named);
        self.refused_named.sort();
        self.refused_named.truncate(LISTED);
        for (into, byte) in self.digest.iter_mut().zip(other.digest) {
            *into ^= byte;
        }
        for (why, count) in other.inexact {
            *self.inexact.entry(why).or_default() += count;
        }
        for (rung, count) in other.rungs {
            *self.rungs.entry(rung).or_default() += count;
        }
        for (why, count) in other.unprepared {
            *self.unprepared.entry(why).or_default() += count;
        }
        self.panics += other.panics;
        self.valid += other.valid;
        self.invalid += other.invalid;
        self.unchecked += other.unchecked;
        self.capped += other.capped;
        for (sum, count) in self.water.iter_mut().zip(other.water) {
            *sum += count;
        }
        for (sum, count) in self.halves.iter_mut().zip(other.halves) {
            *sum += count;
        }
        for (why, count) in other.halves_refused {
            *self.halves_refused.entry(why).or_default() += count;
        }
        self.messages.extend(other.messages);
        self.messages.truncate(KEPT);
        self.exact.merge(other.exact);
        self.digests.extend(other.digests);
        self.kept.extend(other.kept);
        self.meshes.extend(other.meshes);
    }

    /// Translates the container `data` named `name`, whose program is
    /// `program`, for this machine's card, validates what it makes and
    /// counts its size; where `wanted` gives the pack's pairs, notes what
    /// the exact forms work follows.
    pub(crate) fn lower(
        &mut self,
        data: &[u8],
        program: &native::Program,
        name: &str,
        wanted: Option<&Wanted>,
    ) {
        let options = card_options();
        count_water(self, data, program, &options);
        let outcome = std::panic::catch_unwind(|| translate_ranked(data, &options));
        let (translated, rung) = match outcome {
            Ok((Ok(translated), rung)) => (translated, rung),
            Ok((Err(TranslateError::Refused(refusal)), _)) => {
                *self.refused.entry(refusal.reason).or_default() += 1;
                if self.refused_named.len() < LISTED {
                    let short = blake3::hash(data).to_hex()[..16].to_string();
                    self.refused_named.push((short, refusal.reason));
                }
                return;
            }
            Ok((Err(error), _)) => {
                *self.unprepared.entry(error.to_string()).or_default() += 1;
                return;
            }
            Err(_) => {
                self.panics += 1;
                return;
            }
        };
        for &why in &translated.finished.inexact {
            *self.inexact.entry(why).or_default() += 1;
        }
        if let Some(rung) = rung.filter(|&rung| rung != Rung::Plain) {
            *self.rungs.entry(rung.name()).or_default() += 1;
        }
        let container = &translated.finished.container;
        let mut both = blake3::Hasher::new();
        both.update(data);
        both.update(container);
        let own = both.finalize();
        for (into, byte) in self.digest.iter_mut().zip(own.as_bytes()) {
            *into ^= byte;
        }
        if std::env::var_os(DIGESTS).is_some() {
            let short = blake3::hash(data).to_hex()[..16].to_string();
            self.digests.push((
                short,
                own.to_hex()[..32].to_string(),
                container.len(),
                rung.map_or("none", Rung::name),
            ));
        }
        let mut capped = false;
        match sign_dxil(container) {
            Some(Ok(_)) => self.valid += 1,
            Some(Err(messages))
                if messages.matches("error:").count() == 1 && messages.contains(PAST_CAP) =>
            {
                self.capped += 1;
                capped = true;
                self.meshes.insert(
                    crate::exact::digest(data),
                    Capped {
                        short: blake3::hash(data).to_hex()[..16].to_string(),
                        name: name.to_owned(),
                        data: data.to_vec(),
                        program: container.clone(),
                    },
                );
            }
            Some(Err(messages)) => {
                self.invalid += 1;
                if self.messages.len() < KEPT {
                    self.messages.push(format!("{name}: {messages}"));
                }
            }
            None => self.unchecked += 1,
        }
        self.sizes
            .entry(program.stage.name())
            .or_default()
            .push(container.len() as u64);
        let laid = layout(&[(Visibility::All, &translated)], false, false, false);
        let listed = u32::try_from(translated.listed.len()).unwrap_or(u32::MAX);
        self.roots.push((laid.dwords(), listed));
        let words = &translated.user_words;
        if words
            .iter()
            .any(|word| word.kind == WordKind::Host(HostWord::Zero))
        {
            let [programs, read] = self.hidden.entry(program.stage.name()).or_default();
            *programs += 1;
            *read += u64::try_from(words.len()).map_or(0, |count| count.saturating_sub(1));
        }
        if let Some(wanted) = wanted {
            self.exact
                .note((data, name), program, (&translated, rung), capped, wanted);
        }
        if matches!(&program.io, StageIo::Pixel { patches, .. } if !patches.is_empty()) {
            self.lower_halves(data, &options);
        }
        if program.stage != Stage::Cs {
            let mut kept = translated;
            kept.finished.container = Vec::new();
            kept.views = Vec::new();
            self.kept.insert(crate::exact::digest(data), kept);
        }
    }

    /// Translates the container `data` again with `options` and every
    /// target taking 16-bit floats, validates what it makes and counts it.
    fn lower_halves(&mut self, data: &[u8], options: &Options) {
        let mut halves = *options;
        halves.switches.colour_exports = ColourExports([ColourExport::Float16; 8]);
        let [lowered, refused, valid, invalid] = &mut self.halves;
        match std::panic::catch_unwind(|| translate_ranked(data, &halves)) {
            Ok((Ok(translated), _)) => {
                *lowered += 1;
                match sign_dxil(&translated.finished.container) {
                    Some(Ok(_)) => *valid += 1,
                    Some(Err(_)) => *invalid += 1,
                    None => {}
                }
            }
            Ok((Err(error), _)) => {
                *refused += 1;
                *self.halves_refused.entry(error.to_string()).or_default() += 1;
            }
            Err(_) => {
                *refused += 1;
                *self
                    .halves_refused
                    .entry(String::from("a panic"))
                    .or_default() += 1;
            }
        }
    }
}

/// The water patches `program`, of the container `data`, takes on the card
/// `options` describe, counted into `lowered` with whether the patched
/// program lowers.
fn count_water(lowered: &mut Lowered, data: &[u8], program: &native::Program, options: &Options) {
    let Ok(container) = ProgramContainer::parse(data) else {
        return;
    };
    let patched = patch_water(
        container.digest,
        program,
        options.host.widest_wave,
        WaterSwitches::default(),
    );
    let Ok(Some((made, which))) = patched else {
        return;
    };
    let lowers = prepare(&made).is_ok_and(|prepared| {
        lower_program(&LowerInput {
            program: 0,
            native: &made,
            prepared: &prepared,
            signatures: &ConsoleSignatures::default(),
            host: options.host,
            switches: options.switches,
            modes: LowerModes::default(),
        })
        .is_ok()
    });
    for (count, taken) in lowered.water.iter_mut().zip([
        which.light_writers,
        which.tile_append,
        which.local_plain,
        lowers,
    ]) {
        *count += u64::from(taken);
    }
}

/// What the translation is told of this machine's card, an NVIDIA one:
/// its float forms, waves of 32 lanes and graphics stages that read their
/// user data at rows the driver cannot know unless `RAVANA_USER_ZERO` is
/// `0`, or with `--rdna` an AMD RDNA 2
/// card's float forms and waves of up to 64 lanes, with `--layer` under the
/// compatibility layer, an NVIDIA card's raw accesses' bytes then held
/// below 2 GiB unless `RAVANA_LAYER_BOUNDED_OFFSETS` is `0`, as a game
/// run's are, with `--capped` its view heap's
/// null slot and the title slots it keeps as a game run's are, with
/// `--reports` besides the first title slot whose reads are reported and
/// with `--events` that programs report their events, tables read through
/// lists unless `RAVANA_TABLE_LISTS` is `0`, as a
/// game run reads them, their constant buffers as root constant views
/// unless `RAVANA_LISTS_BY_ADDRESS` is `0`, buffers read through their
/// records with the fed heap first and split pages where
/// `RAVANA_BUFFER_RECORDS` is `1` and what they stand on is on, the split
/// values those of the run `RAVANA_ADDRESS_RUN` sizes, those whose records
/// do not read by address through the buffer handles they name where
/// `RAVANA_BUFFER_HANDLES` is `1` too, textures through their records where
/// `RAVANA_IMAGE_RECORDS` is `1` and what they stand on is on, the handles
/// of both in the region laid out in the capped heap or the whole one as a
/// game run lays it out, and the lowering's and the ladder's switches as
/// the environment sets them,
/// so a corpus can be taken in another order, with other forms or with a
/// lowering switch on.
pub(crate) fn card_options() -> Options {
    let read = |name: &str| std::env::var(name).ok();
    let capped = CAPPED.load(std::sync::atomic::Ordering::Relaxed);
    let reported = capped && REPORTED.load(std::sync::atomic::Ordering::Relaxed);
    let events = capped && EVENTS.load(std::sync::atomic::Ordering::Relaxed);
    let amd = RDNA_CARD.load(std::sync::atomic::Ordering::Relaxed);
    let layered = LAYERED.load(std::sync::atomic::Ordering::Relaxed);
    let records = buffer_records(read);
    let laid = handle_region(capped);
    let images = image_records(read) && images_need(read).0 && laid.is_some();
    let handled = records && buffer_handles(read) && laid.is_some();
    let region = laid.filter(|_| images || handled);
    let (float_forms, widest_wave) = if amd {
        (RDNA, RDNA_WAVE)
    } else {
        (NVIDIA, NVIDIA_WAVE)
    };
    Options {
        host: HostFacts {
            float_forms,
            widest_wave,
            amd,
            nvidia: !amd,
            rdna: if amd { RDNA_GENERATION } else { 0 },
            layered,
            bounded_offsets: layered
                && !amd
                && read("RAVANA_LAYER_BOUNDED_OFFSETS").as_deref() != Some("0"),
            null_slot: if capped { CAPPED_NULL } else { 0 },
            title_slots: if capped {
                ravana_programs::emit::binding::title_slots(CAPPED_NULL, None)
            } else {
                0
            },
            report_from: if reported {
                ravana_programs::emit::binding::report_from(CAPPED_NULL, None)
            } else {
                0
            },
            table_lists: read("RAVANA_TABLE_LISTS").as_deref() != Some("0"),
            lists_by_address: read("RAVANA_TABLE_LISTS").as_deref() != Some("0")
                && read("RAVANA_LISTS_BY_ADDRESS").as_deref() != Some("0"),
            events,
            buffer_records: records,
            buffer_handles: handled,
            split_first: if records {
                split_first(address_run(read))
            } else {
                0
            },
            copies_run: if records { address_run(read) } else { 0 },
            fed_path: records,
            image_records: images,
            handle_base: region.map_or(0, |region| region.base),
            handles: region.map_or(0, |region| region.handles),
            ..HostFacts::default()
        },
        switches: lower_switches(read),
        ladder: ladder_switches(read),
    }
}

/// The region of handles a game run's view heaps hold, as
/// `RAVANA_HANDLE_SLOTS` asks, the textures' and the buffers' alike: in a
/// heap capped at a million views where `capped`, else in one of every slot
/// the title may use; none for 0.
fn handle_region(capped: bool) -> Option<Layout> {
    let views = if capped { CAPPED_NULL + 1 } else { WHOLE };
    layout_for(ViewLimit {
        views,
        twins: false,
    })
}

/// The rows of `roots`, each lowered program's dwords of a root signature
/// laid out alone and the constant buffers it reads from its tables as root
/// constant views: the dwords' spread and those past half of 64, and the
/// programs reading such constant buffers, how many in all and most in one.
fn roots_report(out: &mut String, roots: &[(u32, u32)]) {
    let mut dwords: Vec<u32> = roots.iter().map(|&(dwords, _)| dwords).collect();
    dwords.sort_unstable();
    let at = |share: usize| dwords.get(dwords.len() * share / 100).copied().unwrap_or(0);
    let past_half = dwords.iter().filter(|&&used| used > 32).count();
    let rooted = roots.iter().filter(|&&(_, listed)| listed > 0).count();
    let entries: u64 = roots.iter().map(|&(_, listed)| u64::from(listed)).sum();
    let most = roots.iter().map(|&(_, listed)| listed).max().unwrap_or(0);
    let _ = writeln!(
        out,
        "  root signatures laid out alone: median {} dwords, p99 {}, max {}, {past_half} past 32; table constant buffers as root views: {rooted} programs, {entries} in all, at most {most} in one",
        at(50),
        at(99),
        dwords.last().copied().unwrap_or(0),
    );
}

/// The row of `hidden`, the programs reading their user data at rows the
/// driver cannot know by stage with the user words they read so: how many
/// in all and of each stage, and the words.
fn hidden_report(out: &mut String, hidden: &BTreeMap<&'static str, [u64; 2]>) {
    let programs: u64 = hidden.values().map(|&[programs, _]| programs).sum();
    let words: u64 = hidden.values().map(|&[_, words]| words).sum();
    let stages: Vec<String> = hidden
        .iter()
        .map(|(stage, [programs, _])| format!("{stage} {programs}"))
        .collect();
    let _ = writeln!(
        out,
        "  user data at rows the driver cannot know: {programs} programs ({}), {words} user words read so besides the host's zero",
        stages.join(", ")
    );
}

/// `bytes` in KiB.
#[expect(
    clippy::cast_precision_loss,
    reason = "program sizes are far below 2^52 bytes"
)]
fn kib(bytes: u64) -> f64 {
    bytes as f64 / 1024.0
}

/// The median, 90th and 99th percentiles and largest of `sizes`, sorted,
/// in KiB.
fn spread(sizes: &[u64]) -> String {
    let at = |share: usize| {
        let place = (sizes.len() * share / 100).min(sizes.len().saturating_sub(1));
        sizes.get(place).map_or(0.0, |&size| kib(size))
    };
    format!(
        "median {:.1} KiB, p90 {:.1}, p99 {:.1}, max {:.1}",
        at(50),
        at(90),
        at(99),
        at(100)
    )
}

/// The sizes of the programs in the reference's shader cache in `folder`,
/// by stage; none when it is not there.
fn cached_sizes(folder: &Path) -> BTreeMap<&'static str, Vec<u64>> {
    let mut sizes: BTreeMap<&'static str, Vec<u64>> = BTreeMap::new();
    let Ok(shelves) = std::fs::read_dir(folder) else {
        return sizes;
    };
    for entry in shelves
        .flatten()
        .flat_map(|shelf| std::fs::read_dir(shelf.path()))
        .flatten()
        .flatten()
    {
        let Ok(bytes) = std::fs::read(entry.path()) else {
            continue;
        };
        let word = |at: usize| {
            bytes
                .get(at..at + 4)
                .and_then(|word| word.try_into().ok())
                .map(u32::from_le_bytes)
        };
        if bytes.get(..4) != Some(CACHED.as_slice()) {
            continue;
        }
        let (Some(stage), Some(size)) = (word(4), word(8)) else {
            continue;
        };
        if let Some(&stage) = usize::try_from(stage)
            .ok()
            .and_then(|stage| CACHED_STAGES.get(stage))
        {
            sizes.entry(stage).or_default().push(u64::from(size));
        }
    }
    for list in sizes.values_mut() {
        list.sort_unstable();
    }
    sizes
}

/// The rows of `lowered`, and of the reference's cache in `reference` when
/// one is named.
pub(crate) fn report(out: &mut String, lowered: &Lowered, reference: Option<&Path>) {
    let made: usize = lowered.sizes.values().map(Vec::len).sum();
    let refused: u64 = lowered.refused.values().sum();
    let unprepared: u64 = lowered.unprepared.values().sum();
    let _ = writeln!(
        out,
        "lowering {made} programs for the card's float forms, {refused} refused, {unprepared} not prepared, {} panics; validator {} pass, {} fail, {} unchecked, {} past the mesh output cap the drivers take",
        lowered.panics, lowered.valid, lowered.invalid, lowered.unchecked, lowered.capped
    );
    let digest = lowered.digest.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    });
    let _ = writeln!(out, "  lowered bytes digest {digest}");
    for (short, reason) in &lowered.refused_named {
        let _ = writeln!(out, "  refused {short}: {reason}");
    }
    let host = card_options().host;
    if host.null_slot != 0 {
        let _ = writeln!(
            out,
            "  told a capped card's view heap: null slot {}, title slots {}, reads reported from {}{}",
            host.null_slot,
            host.title_slots,
            host.report_from,
            if host.events { ", events reported" } else { "" }
        );
    }
    let [light_writers, tile_append, local_plain, lowering] = lowered.water;
    let _ = writeln!(
        out,
        "  water patches for the card: light writers on {light_writers} programs, tile append on {tile_append}, local to plain on {local_plain}; {lowering} of the patched programs lower"
    );
    let [halves, halves_refused, halves_valid, halves_invalid] = lowered.halves;
    let _ = writeln!(
        out,
        "  pixel programs exporting 16-bit floats to every target: {halves} lowered, {halves_refused} refused; validator {halves_valid} pass, {halves_invalid} fail"
    );
    for (why, count) in &lowered.halves_refused {
        let _ = writeln!(out, "  16-bit floats refused: {why} {count}");
    }
    let mut reasons: Vec<(&&str, &u64)> = lowered.refused.iter().collect();
    reasons.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    for (reason, count) in reasons.iter().take(LISTED) {
        let _ = writeln!(out, "  {reason} {count}");
    }
    if reasons.len() > LISTED {
        let rest: u64 = reasons.iter().skip(LISTED).map(|&(_, count)| *count).sum();
        let _ = writeln!(out, "  {} other reasons {rest}", reasons.len() - LISTED);
    }
    for (why, count) in &lowered.unprepared {
        let _ = writeln!(out, "  not prepared: {why} {count}");
    }
    for (why, count) in &lowered.inexact {
        let _ = writeln!(out, "  inexact: {why} {count}");
    }
    for (rung, count) in &lowered.rungs {
        let _ = writeln!(out, "  ladder: {rung} {count}");
    }
    for message in &lowered.messages {
        let _ = writeln!(out, "  invalid: {message}");
    }
    for (stage, sizes) in &lowered.sizes {
        let mut sizes = sizes.clone();
        sizes.sort_unstable();
        let _ = writeln!(out, "  {stage} lowered {}: {}", sizes.len(), spread(&sizes));
    }
    let mut all: Vec<u64> = lowered.sizes.values().flatten().copied().collect();
    all.sort_unstable();
    let _ = writeln!(out, "  every stage lowered {}: {}", all.len(), spread(&all));
    let over = |least: u64| all.iter().filter(|&&size| size >= least).count();
    let _ = writeln!(
        out,
        "  every stage lowered {} bytes in all, {} programs of 64 KiB or more, {} of 256 KiB or more",
        all.iter().sum::<u64>(),
        over(64 << 10),
        over(256 << 10)
    );
    roots_report(out, &lowered.roots);
    hidden_report(out, &lowered.hidden);
    if let Some(folder) = reference {
        let cached = cached_sizes(folder);
        let held: usize = cached.values().map(Vec::len).sum();
        let _ = writeln!(
            out,
            "the reference's cache {held} programs, those one run translated"
        );
        for (stage, sizes) in &cached {
            let _ = writeln!(out, "  {stage} {}: {}", sizes.len(), spread(sizes));
        }
    }
}
