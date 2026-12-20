//! The replacements' card harness: a program's translation and its
//! replacement run on the card over the same inputs, each over copies of
//! its own, what each wrote compared and the card time each took; the
//! console's programs read from the game's shader archive where
//! `RAVANA_GAME_DIR` names the dump, translated as the runtime translates
//! them on a card capping its view heap; and the mechanism's own test, a
//! console program made here, run against a replacement doing what it
//! does and one doing otherwise. A second mode runs a program's two
//! translations instead, without records and reading buffers through their
//! records (`RAVANA_BUFFER_RECORDS`), over the same views, each buffer view
//! for reading laid in made-up title memory by turns, in the fed graphics
//! heap, a buffer object's pages, half of a split page or where its record
//! is not exact, and the view of an entry read only through a record that
//! reads by address showing a decoy.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;

use ravana_d3d::{
    BufferView, ComputeProgram, DescriptorHeap, Gpu, RootParameter as Root, RootView, SamplerHeap,
    SamplerState, StaticSampler as HostSampler, TexelFormat, Timestamps,
};

use super::{
    NULL_SLOT, Replacement, TITLE_SLOTS, built_in, other_group, other_interface, read,
    read_built_in, undeclared,
};
use crate::archive;
use crate::container::tests::build;
use crate::container::{Container, Tag};
use crate::emit::binding::{
    BY_ADDRESS, DIRECTORY_PAGES, DIRECTORY_SLOT, FAULT_DWORDS, FAULTS_SLOT, FED_START_SHIFT,
    FED_VALUE, HostWord, IMAGE_SLOT, LISTS_SLOT, NOT_EXACT, ROOT_SPACE, SPLIT_ENTRIES,
    SPLIT_SLOT_BYTES, SUB_PAGES, WordKind, split_first,
};
use crate::emit::switches::{host_float, ladder_switches, lower_switches};
use crate::emit::translate::tests::{fspx, storing};
use crate::emit::translate::{HostProgram, Options, translate};
use crate::lift;
use crate::lower::card::{HeapView, Held, Resource, dwords_of, filled, gpus_of_wave, resource};
use crate::lower::options::HostFacts;
use crate::native::{self, Binding, RootKind, Stage};

/// The lanes of the card's waves the translations are made for.
const CARD_WAVE: u32 = 32;

/// The runs a program's card time is the median of.
const TIMED_RUNS: usize = 7;

/// A root view the harness binds: what it gives, its register in space 1
/// and the dwords of its buffer.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RootBuffer<'a> {
    /// What it gives.
    pub(crate) kind: RootView,
    /// Its register.
    pub(crate) register: u32,
    /// The dwords of its buffer.
    pub(crate) dwords: &'a [u32],
}

/// What a program runs over: its user data by index, the views of the
/// view heap, the samplers of the sampler heap by slot, its root views and
/// the groups dispatched.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Inputs<'a> {
    /// The user data, by index.
    pub(crate) user: &'a [u32],
    /// The views of the view heap.
    pub(crate) views: &'a [HeapView<'a>],
    /// The samplers of the sampler heap, by slot.
    pub(crate) samplers: &'a [SamplerState],
    /// The root views.
    pub(crate) roots: &'a [RootBuffer<'a>],
    /// The groups dispatched along X, Y and Z.
    pub(crate) groups: [u32; 3],
    /// The slots of views for writing whose bytes are inputs only, which
    /// the outputs leave out: the copies a form reading records reads.
    pub(crate) unread: &'a [u32],
}

/// How an output's bytes read: as 32-bit words, 16-bit halves or bits
/// that only compare alike.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Element {
    /// Words of 32 bits, floats where a rule compares floats.
    Word,
    /// Halves of 16 bits, half floats where a rule compares floats.
    Half,
    /// Words of 32 bits of integers, normalised channels or packed small
    /// floats, compared exactly whatever the rule.
    Bits,
}

/// What a run wrote: the bytes of each writable view of the heap, then of
/// each root view it may write, in order, with how each reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Written {
    /// The outputs' bytes and how each reads.
    pub(crate) outputs: Vec<(Vec<u8>, Element)>,
}

/// How two runs' outputs are compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rule {
    /// Every byte the same.
    Exact,
    /// Every element the same bits, or as floats both NaN or at most this
    /// many units in the last place apart.
    Floats(u32),
}

/// The options the runtime translates with on a card capping its view
/// heap whose waves have 32 lanes: its null slot and the title slots it
/// keeps by default, no raw twins, the float forms of the card's own
/// operations, tables read through lists unless `RAVANA_TABLE_LISTS` is
/// `0`, as the runtime reads them, and the switches as the environment sets
/// them.
pub(crate) fn card_options() -> Options {
    let read = |name: &str| std::env::var(name).ok();
    Options {
        host: HostFacts {
            null_slot: NULL_SLOT,
            title_slots: TITLE_SLOTS,
            float_forms: host_float(None),
            raw_twins: 0,
            widest_wave: CARD_WAVE,
            table_lists: read("RAVANA_TABLE_LISTS").as_deref() != Some("0"),
            ..HostFacts::default()
        },
        switches: lower_switches(read),
        ladder: ladder_switches(read),
    }
}

/// The root parameters and static samplers the runtime gives `program`:
/// its user data as root constants, rows of four; its root views in their
/// space; the view heap for each table of ordered views; and its immediate
/// samplers, as a card without anisotropic filters of a point mip filter
/// takes them.
fn layout(program: &HostProgram) -> (Vec<Root>, Vec<HostSampler>) {
    let finished = &program.finished;
    let mut parameters = Vec::new();
    if finished.user_dwords > 0 {
        parameters.push(Root::Constants {
            register: 0,
            count: finished.user_dwords.next_multiple_of(4),
        });
    }
    for (slots, kind) in [
        (&finished.root_cbvs, RootView::Cbv),
        (&finished.root_srvs, RootView::Srv),
        (&finished.root_uavs, RootView::Uav),
    ] {
        parameters.extend(slots.iter().map(|&register| Root::View {
            kind,
            register,
            space: ROOT_SPACE,
        }));
    }
    parameters.extend(finished.ordered.iter().map(|table| Root::HeapViews {
        first: table.space,
        count: 1,
    }));
    let samplers = (0..)
        .zip(&program.static_samplers)
        .map(|(register, sampler)| {
            let sampler = sampler.for_host(false);
            HostSampler {
                register,
                filter: sampler.filter,
                address: sampler.address,
                mip_lod_bias: sampler.mip_lod_bias,
                max_anisotropy: sampler.max_anisotropy,
                comparison: sampler.comparison,
                border: sampler.border,
                min_lod: sampler.min_lod,
                max_lod: sampler.max_lod,
            }
        })
        .collect();
    (parameters, samplers)
}

/// The root views of `program` in parameter order after its user data,
/// each its kind and register.
fn root_views(program: &HostProgram) -> Vec<(RootView, u32)> {
    let finished = &program.finished;
    [
        (&finished.root_cbvs, RootView::Cbv),
        (&finished.root_srvs, RootView::Srv),
        (&finished.root_uavs, RootView::Uav),
    ]
    .into_iter()
    .flat_map(|(slots, kind)| slots.iter().map(move |&register| (kind, register)))
    .collect()
}

/// How the texels of `format` read as elements.
const fn element_of(format: TexelFormat) -> Element {
    match format {
        TexelFormat::Rgba16Float | TexelFormat::R16Float | TexelFormat::Rg16Float => Element::Half,
        TexelFormat::R32Float | TexelFormat::Rgba32Float => Element::Word,
        TexelFormat::R32Uint
        | TexelFormat::R32Sint
        | TexelFormat::Rg32Uint
        | TexelFormat::Rgba8Unorm
        | TexelFormat::Rgba32Uint
        | TexelFormat::R11g11b10Float => Element::Bits,
    }
}

/// Runs `code` on `gpu` under the root signature the runtime gives the
/// translation `program`, over fresh copies of `inputs`: what it wrote,
/// and the card time of a dispatch, the median of [`TIMED_RUNS`] more over
/// what the first left.
///
/// # Panics
///
/// Panics when the card refuses the program or a resource, a root view
/// the program declares is not given, or the card is lost.
pub(crate) fn run(
    gpu: &mut Gpu,
    program: &HostProgram,
    code: &[u8],
    inputs: &Inputs<'_>,
) -> (Written, Duration) {
    let (parameters, samplers) = layout(program);
    let made = ComputeProgram::from_dxil_sampled(gpu, code, &parameters, &samplers, true)
        .unwrap_or_else(|error| panic!("the card refuses the program: {error:?}"));
    let viewed: Vec<Resource> = inputs
        .views
        .iter()
        .map(|view| resource(gpu, view))
        .collect();
    let count = inputs
        .views
        .iter()
        .map(|view| view.slot + 1)
        .max()
        .unwrap_or(1);
    let heap = DescriptorHeap::new(gpu, count).unwrap();
    for (view, made) in inputs.views.iter().zip(&viewed) {
        match (view.held, made) {
            (Held::Buffer(seen, _), Resource::Buffer(buffer)) => heap
                .buffer_view(gpu, view.slot, buffer, seen, view.writable)
                .unwrap(),
            (
                Held::Texture(_, _, seen, _) | Held::Levels(_, _, seen, _),
                Resource::Texture(texture),
            ) => {
                heap.texture_view(gpu, view.slot, texture, seen, view.writable)
                    .unwrap();
            }
            (Held::Nothing, Resource::Nothing) => {
                heap.null_texture_view(gpu, view.slot).unwrap();
            }
            _ => unreachable!("each view holds what it was made of"),
        }
    }
    let sampler_heap = (!inputs.samplers.is_empty()).then(|| {
        let heap = SamplerHeap::new(gpu, u32::try_from(inputs.samplers.len()).unwrap()).unwrap();
        for (slot, &state) in (0..).zip(inputs.samplers) {
            heap.sampler(gpu, slot, state).unwrap();
        }
        heap
    });
    let declared = root_views(program);
    let roots: Vec<(RootView, ravana_d3d::Buffer)> = declared
        .iter()
        .map(|&(kind, register)| {
            let given = inputs
                .roots
                .iter()
                .find(|root| root.register == register && root.kind == kind)
                .unwrap_or_else(|| panic!("no root view {kind:?} {register} given"));
            (
                kind,
                filled(gpu, given.dwords, crate::lower::card::VIEW_BYTES),
            )
        })
        .collect();
    let mut constants = inputs.user.to_vec();
    constants.resize(
        usize::try_from(program.finished.user_dwords.next_multiple_of(4)).unwrap(),
        0,
    );
    let first = u32::from(program.finished.user_dwords > 0);
    let stamps = Timestamps::new(gpu, 2).unwrap();
    let dispatch = |gpu: &mut Gpu| {
        gpu.run(|commands| {
            match &sampler_heap {
                Some(samplers) => commands.use_heaps(&heap, samplers),
                None => commands.use_heap(&heap),
            }
            commands.use_program(&made);
            if first == 1 {
                commands.root_constants(0, &constants);
            }
            for (index, (kind, buffer)) in (first..).zip(&roots) {
                match kind {
                    RootView::Cbv => commands.root_cbv(index, buffer),
                    RootView::Srv => commands.root_srv(index, buffer),
                    RootView::Uav => commands.root_uav(index, buffer),
                }
            }
            commands.timestamp(&stamps, 0);
            let [x, y, z] = inputs.groups;
            commands.dispatch(x.max(1), y.max(1), z.max(1));
            commands.timestamp(&stamps, 1);
            commands.resolve(&stamps);
        })
        .unwrap_or_else(|error| panic!("the card did not run the program: {error:?}"));
        stamps.between(0, 1).unwrap_or_default()
    };
    dispatch(gpu);
    let written = written(gpu, inputs, &viewed, &roots);
    let mut times: Vec<Duration> = (0..TIMED_RUNS).map(|_| dispatch(gpu)).collect();
    times.sort_unstable();
    (written, times[times.len() / 2])
}

/// The first run's outputs: each writable view's bytes, then each root
/// UAV's dwords. As the timed runs come after it, a program that reads
/// what it writes would show the last run's: so the outputs are read from
/// a run of their own first.
fn written(
    gpu: &mut Gpu,
    inputs: &Inputs<'_>,
    viewed: &[Resource],
    roots: &[(RootView, ravana_d3d::Buffer)],
) -> Written {
    let mut outputs = Vec::new();
    for (view, made) in inputs.views.iter().zip(viewed) {
        if !view.writable || inputs.unread.contains(&view.slot) {
            continue;
        }
        match (view.held, made) {
            (Held::Buffer(_, dwords), Resource::Buffer(buffer)) => {
                let words = dwords_of(buffer, dwords.len() * 4);
                outputs.push((
                    words.iter().flat_map(|word| word.to_le_bytes()).collect(),
                    Element::Word,
                ));
            }
            (Held::Texture(format, ..) | Held::Levels(format, ..), Resource::Texture(texture)) => {
                outputs.push((texture.download(gpu).unwrap(), element_of(format)));
            }
            _ => {}
        }
    }
    for ((kind, buffer), given) in roots.iter().zip(inputs.roots) {
        if *kind == RootView::Uav {
            let words = dwords_of(buffer, given.dwords.len() * 4);
            outputs.push((
                words.iter().flat_map(|word| word.to_le_bytes()).collect(),
                Element::Word,
            ));
        }
    }
    Written { outputs }
}

/// Whether the floats of bits `a` and `b`, of `bits` bits, are both NaN,
/// both zero whatever their signs, or of one sign and at most `ulps` units
/// in the last place apart; a NaN is near no number.
fn near(a: u32, b: u32, bits: u32, ulps: u32) -> bool {
    let (exponent, mantissa, sign) = if bits == 16 {
        (0x7C00, 0x03FF, 0x8000)
    } else {
        (0x7F80_0000, 0x007F_FFFF, 0x8000_0000)
    };
    let nan = |value: u32| value & exponent == exponent && value & mantissa != 0;
    if nan(a) || nan(b) {
        return nan(a) && nan(b);
    }
    if (a ^ b) & sign != 0 {
        return a & !sign == 0 && b & !sign == 0;
    }
    (a & !sign).abs_diff(b & !sign) <= ulps
}

/// Compares the outputs of two runs under `rule`.
///
/// # Errors
///
/// Returns where they first differ, and how many elements differ.
pub(crate) fn compare(first: &Written, second: &Written, rule: Rule) -> Result<(), String> {
    if first.outputs.len() != second.outputs.len() {
        return Err(String::from("the runs wrote a different number of outputs"));
    }
    for (index, ((a, element), (b, _))) in first.outputs.iter().zip(&second.outputs).enumerate() {
        if a.len() != b.len() {
            return Err(format!(
                "output {index}: {} bytes against {}",
                a.len(),
                b.len()
            ));
        }
        let size = if *element == Element::Half { 2 } else { 4 };
        let value = |bytes: &[u8], at: usize| {
            bytes[at..at + size]
                .iter()
                .rev()
                .fold(0_u32, |word, &byte| word << 8 | u32::from(byte))
        };
        let mut differing = 0_usize;
        let mut first_at = None;
        for at in (0..a.len() - a.len() % size).step_by(size) {
            let (x, y) = (value(a, at), value(b, at));
            let same = match (rule, element) {
                (Rule::Exact, _) | (_, Element::Bits) => x == y,
                (Rule::Floats(ulps), _) => {
                    x == y || near(x, y, u32::try_from(size * 8).unwrap(), ulps)
                }
            };
            if !same {
                differing += 1;
                first_at.get_or_insert((at, x, y));
            }
        }
        if let Some((at, x, y)) = first_at {
            return Err(format!(
                "output {index}: {differing} of {} elements differ, the first at byte {at}: {x:#x} against {y:#x}",
                a.len() / size
            ));
        }
    }
    Ok(())
}

/// The game's shader archive, read once; none without `RAVANA_GAME_DIR`.
fn game_archive() -> Option<&'static [u8]> {
    static ARCHIVE: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    ARCHIVE
        .get_or_init(crate::pack::tests::game_archive)
        .as_deref()
}

/// The console container of the program whose short hash is `short`,
/// from the game's shader archive; none without `RAVANA_GAME_DIR` or when
/// the archive holds none.
pub(crate) fn console(short: &str) -> Option<Vec<u8>> {
    static FOUND: Mutex<Option<HashMap<String, Vec<u8>>>> = Mutex::new(None);
    if let Some(found) = FOUND
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .and_then(|found| found.get(short).cloned())
    {
        return Some(found);
    }
    let wanted = u64::from_str_radix(short, 16).ok()?;
    let data = game_archive()?;
    let container = archive::records(data)
        .filter_map(|record| record.unpack().ok())
        .find(|container| lift::key(container) == wanted)?;
    FOUND
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert_with(HashMap::new)
        .insert(short.to_owned(), container.clone());
    Some(container)
}

/// The card's time of each run, as the log of a test says it.
fn milliseconds(time: Duration) -> f64 {
    time.as_secs_f64() * 1000.0
}

/// The built-in replacement of the compute program of short hash `short`
/// a host told `options` takes, read: the variant they ask for where they
/// ask for one.
///
/// # Panics
///
/// Panics when the host takes none for it or it does not read.
fn taken(options: &Options, short: &str) -> Replacement {
    let entry = built_in(options, short, "compute")
        .unwrap_or_else(|| panic!("{short} has no built-in replacement the card takes"));
    let (_, replacement) = read_built_in(entry).unwrap();
    replacement
}

/// Runs the built-in replacement of the console program `short` and that
/// program's translation over `inputs` on the card, as [`exactly_with`]
/// does with the options the runtime translates with there.
///
/// # Panics
///
/// Panics as [`exactly_with`] does.
pub(crate) fn exactly(short: &str, inputs: &Inputs<'_>, rule: Rule) {
    exactly_with(short, &card_options(), inputs, rule);
}

/// Runs the built-in replacement of the console program `short` a host
/// told `options` takes and that program's translation with `options`
/// over `inputs` on the card, and holds what they write to `rule`; first
/// holds the replacement to the translation it meets: the interface it
/// names, the bindings it may make and the group it runs. Skipped without
/// the game's archive or a card whose waves have 32 lanes.
///
/// # Panics
///
/// Panics when the program does not translate, the host takes no built-in
/// replacement for it, the replacement does not fit the translation, or
/// the two write otherwise than `rule` allows.
#[expect(
    clippy::print_stdout,
    reason = "the card time of each is the test's record of what the replacement gains"
)]
pub(crate) fn exactly_with(short: &str, options: &Options, inputs: &Inputs<'_>, rule: Rule) {
    let Some(container) = console(short) else {
        return;
    };
    let Some(mut gpu) = gpus_of_wave(CARD_WAVE).into_iter().last() else {
        return;
    };
    let translation = translate(&container, options)
        .unwrap_or_else(|error| panic!("{short} does not translate: {error}"));
    let replacement = taken(options, short);
    assert_eq!(other_interface(&translation, &replacement), None, "{short}");
    assert_eq!(undeclared(&translation, &replacement), None, "{short}");
    assert_eq!(other_group(&translation, &replacement), None, "{short}");
    let (translated, slow) = run(
        &mut gpu,
        &translation,
        &translation.finished.container,
        inputs,
    );
    let (replaced, fast) = run(&mut gpu, &translation, &replacement.container, inputs);
    println!(
        "{short}: the translation {:.3} ms, the replacement {:.3} ms on the card",
        milliseconds(slow),
        milliseconds(fast)
    );
    if let Err(why) = compare(&translated, &replaced, rule) {
        panic!("{short}: the replacement writes otherwise than the translation: {why}");
    }
}

/// What the built-in replacement of the program of short hash `short` and
/// its translation each write over `inputs` on the card, as
/// [`both_written_with`] gives it with the options the runtime translates
/// with there.
///
/// # Panics
///
/// Panics as [`both_written_with`] does.
pub(crate) fn both_written(short: &str, inputs: &Inputs<'_>) -> Option<(Written, Written)> {
    both_written_with(short, &card_options(), inputs)
}

/// What the built-in replacement of the program of short hash `short` a
/// host told `options` takes and its translation with `options` each write
/// over `inputs` on the card, in that order; none without the game's
/// archive or a card whose waves have 32 lanes.
///
/// # Panics
///
/// Panics when the program does not translate or the host takes no
/// built-in replacement for it.
pub(crate) fn both_written_with(
    short: &str,
    options: &Options,
    inputs: &Inputs<'_>,
) -> Option<(Written, Written)> {
    let container = console(short)?;
    let mut gpu = gpus_of_wave(CARD_WAVE).into_iter().last()?;
    let translation = translate(&container, options)
        .unwrap_or_else(|error| panic!("{short} does not translate: {error}"));
    let replacement = taken(options, short);
    let (replaced, _) = run(&mut gpu, &translation, &replacement.container, inputs);
    let (translated, _) = run(
        &mut gpu,
        &translation,
        &translation.finished.container,
        inputs,
    );
    Some((replaced, translated))
}

/// What the translation with `options` of the console program of short
/// hash `short` writes over `inputs` on the card; none without the game's
/// archive or a card whose waves have 32 lanes.
///
/// # Panics
///
/// Panics when the program does not translate.
pub(crate) fn translated_written(
    short: &str,
    options: &Options,
    inputs: &Inputs<'_>,
) -> Option<Written> {
    let container = console(short)?;
    let mut gpu = gpus_of_wave(CARD_WAVE).into_iter().last()?;
    let translation = translate(&container, options)
        .unwrap_or_else(|error| panic!("{short} does not translate: {error}"));
    let (written, _) = run(
        &mut gpu,
        &translation,
        &translation.finished.container,
        inputs,
    );
    Some(written)
}

/// The views of the copies run a game run's address map makes, whose last
/// eighth's values name split pages.
const ADDRESS_RUN: u32 = 16_384;

/// The first byte of the fed graphics heap of a record form's title
/// memory, a game run's.
const FED_START: u64 = 0xE000_0000;

/// The first page of the buffer objects' copies, past 4 GiB.
const OBJECTS: u64 = 0x2_4000_0000;

/// The first split page.
const SPLITS: u64 = 0x3_8000_0000;

/// The first page of the buffers whose records are not exact.
const INEXACT: u64 = 0x4_C000_0000;

/// The bytes of a page of title memory.
const PAGE: u64 = 1 << 16;

/// The bytes from a page's start, or a split page's half's, to the base
/// of the buffer there, so no base starts one.
const INTO_PAGE: u64 = 0x40;

/// The tag a record starts with.
const TAG: u32 = u32::from_le_bytes(*b"Rv:v");

/// The bit of a directory entry that marks a copy only for reading.
const READ_ONLY: u32 = 1 << 31;

/// The dword every dword of a decoy holds.
const DECOY: u32 = 0xDEAD_BEEF;

/// The options the runtime translates with on a card capping its view
/// heap, as [`card_options`] gives them, buffers read through their
/// records with the fed heap first and split pages.
pub(crate) fn record_options() -> Options {
    let mut options = card_options();
    options.host.buffer_records = true;
    options.host.split_first = split_first(ADDRESS_RUN);
    options.host.copies_run = ADDRESS_RUN;
    options.host.fed_path = true;
    options
}

/// Whether a mode's translations take the gates pass over work no lane
/// takes, as the runtime's do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Gates {
    /// As the runtime translates.
    On,
    /// Without the gates pass.
    Off,
}

impl Gates {
    /// `options` with the gates pass as this says.
    const fn applied(self, mut options: Options) -> Options {
        if matches!(self, Self::Off) {
            options.switches.optimisation = options.switches.optimisation.without_gates();
        }
        options
    }
}

/// Where a buffer read through its record lies in title memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lies {
    /// In the fed graphics heap.
    Fed,
    /// In pages of its own, a buffer object's.
    Object,
    /// In half of a page whose other half another copy answers.
    Split,
    /// Anywhere, its record not exact.
    Inexact,
}

/// The made-up title memory a form reading records reads over a program's
/// views: each buffer view for reading laid out by turns, its record in
/// the image at its slot, the directory and the copies run.
#[derive(Debug)]
struct Title {
    /// Where each laid view's buffer lies, by its slot.
    laid: BTreeMap<u32, Lies>,
    /// The image's dwords, a slot past the highest view's.
    image: Vec<u32>,
    /// The directory's dwords: every page's entry, then the split slots.
    directory: Vec<u32>,
    /// The copies run's first slot, past the views'.
    base: u32,
    /// The copies' dwords by value: value 0's zeros, the fed heap's, then
    /// each object's and each split half's.
    copies: Vec<Vec<u32>>,
}

impl Title {
    /// The title memory of the buffer views for reading of `views`, the
    /// raw and structured ones, by turns in the fed heap, an object's pages,
    /// half of a split page, a buffer past its half's room in pages of its
    /// own, or where the record is not exact; each record's descriptor the
    /// console's of the bytes its view shows, at least
    /// [`crate::lower::card::VIEW_BYTES`] as the harness makes its buffers,
    /// a structured view's of the stride
    /// `stride` gives the view's slot where that is more than a byte, as the
    /// device methods write one for the structured view a game makes for
    /// such an entry.
    fn over(views: &[HeapView<'_>], stride: impl Fn(u32) -> u32) -> Self {
        let slots = views.iter().map(|view| view.slot + 1).max().unwrap_or(1);
        let first_split = split_first(ADDRESS_RUN);
        let mut title = Self {
            laid: BTreeMap::new(),
            image: vec![0; slots as usize * 8],
            directory: vec![0; DIRECTORY_PAGES as usize * 2],
            base: slots.next_multiple_of(64),
            copies: vec![vec![0; 64], Vec::new()],
        };
        let mut fed = vec![0; (INTO_PAGE / 4) as usize];
        let (mut objects, mut splits, mut inexact) = (0, 0, 0);
        let half_room = PAGE / 2 - INTO_PAGE;
        for view in views {
            let (seen, dwords) = match view.held {
                Held::Buffer(seen, dwords) if !view.writable => (seen, dwords),
                _ => continue,
            };
            let stride = match seen {
                BufferView::Raw => stride(view.slot),
                BufferView::Structured(stride) => stride,
                _ => continue,
            };
            let mut bytes = dwords.to_vec();
            bytes.resize(bytes.len().max(crate::lower::card::VIEW_BYTES / 4), 0);
            let size = 4 * bytes.len() as u64;
            let turn = title.laid.len() % 4;
            let lies = match [Lies::Fed, Lies::Object, Lies::Split, Lies::Inexact][turn] {
                Lies::Split if size > half_room => Lies::Object,
                lies => lies,
            };
            let base = match lies {
                Lies::Fed => {
                    let base = FED_START + 4 * fed.len() as u64;
                    fed.extend_from_slice(&bytes);
                    fed.resize(fed.len() + (INTO_PAGE / 4) as usize, 0);
                    base
                }
                Lies::Object => {
                    let base = OBJECTS + objects * PAGE + INTO_PAGE;
                    objects += size.div_ceil(PAGE) + 1;
                    let value = title.copy(bytes);
                    for page in base / PAGE..=(base + size - 1) / PAGE {
                        let start = low(page * PAGE).wrapping_sub(low(base));
                        title.entry(page, [value | READ_ONLY, start]);
                    }
                    base
                }
                Lies::Split => {
                    let near = splits % 2 == 0;
                    let page = SPLITS + splits * PAGE;
                    let base = page + if near { 0 } else { PAGE / 2 } + INTO_PAGE;
                    let value = title.copy(bytes);
                    let other = title.copy(vec![DECOY; (PAGE / 8) as usize]);
                    let (near_value, far_value) =
                        if near { (value, other) } else { (other, value) };
                    let slot = u32::try_from(splits).unwrap();
                    title.entry(page / PAGE, [(first_split + slot) | READ_ONLY, 0]);
                    title.split_slot([near_value, far_value]);
                    splits += 1;
                    base
                }
                Lies::Inexact => {
                    inexact += 1;
                    INEXACT + inexact * PAGE + INTO_PAGE
                }
            };
            let descriptor = match low(size).checked_div(stride).filter(|_| stride > 1) {
                None => [low(base), high(base), low(size), 0x3101_4FAC],
                Some(records) => [low(base), high(base) | stride << 16, records, 0x1101_4FAC],
            };
            let kind = if lies == Lies::Inexact {
                NOT_EXACT
            } else {
                BY_ADDRESS
            };
            let at = view.slot as usize * 8;
            title.image[at..at + 8].copy_from_slice(&[
                TAG,
                0,
                0,
                kind,
                descriptor[0],
                descriptor[1],
                descriptor[2],
                descriptor[3],
            ]);
            title.laid.insert(view.slot, lies);
        }
        title.copies[usize::try_from(FED_VALUE).unwrap()] = fed;
        title
    }

    /// The copies run's views of this memory and their slots, which the
    /// outputs leave out: each value's raw view for writing at the run's
    /// first slot plus the value, and its twin for reading
    /// [`ADDRESS_RUN`] slots past it.
    fn run_views(&self) -> (Vec<HeapView<'_>>, Vec<u32>) {
        let slots: Vec<u32> = (self.base..).take(self.copies.len()).collect();
        let views = slots
            .iter()
            .zip(&self.copies)
            .flat_map(|(&slot, dwords)| {
                [
                    raw(slot, dwords, true),
                    raw(slot + ADDRESS_RUN, dwords, false),
                ]
            })
            .collect();
        let unread = slots
            .iter()
            .flat_map(|&slot| [slot, slot + ADDRESS_RUN])
            .collect();
        (views, unread)
    }

    /// The copies run's value of a new copy of `dwords`.
    fn copy(&mut self, dwords: Vec<u32>) -> u32 {
        self.copies.push(dwords);
        u32::try_from(self.copies.len() - 1).unwrap()
    }

    /// Sets the directory's entry of `page`.
    fn entry(&mut self, page: u64, entry: [u32; 2]) {
        let at = usize::try_from(page * 2).unwrap();
        self.directory[at..at + 2].copy_from_slice(&entry);
    }

    /// Adds a split page's slot past the directory's page entries: the
    /// copies of its near half and its far half, `values`, at entries 1
    /// and 2, each from the byte the page starts at there, and each
    /// sub-page's nibble naming its half's entry.
    fn split_slot(&mut self, values: [u32; 2]) {
        let mut slot = vec![0; (SPLIT_SLOT_BYTES / 4) as usize];
        for (entry, (value, half)) in (1..).zip(values.into_iter().zip([0, PAGE / 2])) {
            let start = 0_u32.wrapping_sub(low(half + INTO_PAGE));
            slot[2 * entry..2 * entry + 2].copy_from_slice(&[value | READ_ONLY, start]);
        }
        for (dword, word) in slot[(SPLIT_ENTRIES * 2) as usize..].iter_mut().enumerate() {
            let entry: u32 = if dword * 8 < (SUB_PAGES / 2) as usize {
                1
            } else {
                2
            };
            *word = (0..8).fold(0, |word, place| word | entry << (4 * place));
        }
        self.directory.extend(slot);
    }

    /// The slots of the views of the entries `program` reads only through
    /// their records where those read by address, its tables starting at
    /// the bytes `starts` gives by root slot.
    fn decoys(&self, program: &HostProgram, starts: &BTreeMap<u32, u32>) -> BTreeSet<u32> {
        program
            .record_reads
            .iter()
            .filter_map(|&(table, entry)| {
                let slot = starts.get(&u32::from(table))? / 32 + entry;
                let lies = self.laid.get(&slot)?;
                (*lies != Lies::Inexact).then_some(slot)
            })
            .collect()
    }

    /// The fed heap's bytes.
    fn fed_bytes(&self) -> u32 {
        u32::try_from(4 * self.copies[usize::try_from(FED_VALUE).unwrap()].len()).unwrap()
    }

    /// The image's slots.
    fn slots(&self) -> u32 {
        u32::try_from(self.image.len() / 8).unwrap()
    }
}

/// The stride the console program's `bindings` give the elements of the
/// view at heap slot `slot`, in the table of `starts` starting latest at or
/// before it: of that table's bindings, the one starting latest at or
/// before the view's dword, as the translation finds an entry's binding; 0
/// where none does.
fn slot_stride(bindings: &[Binding], starts: &BTreeMap<u32, u32>, slot: u32) -> u32 {
    let byte = slot * 32;
    let Some((&table, &start)) = starts
        .iter()
        .filter(|&(_, &start)| start <= byte)
        .max_by_key(|&(_, &start)| start)
    else {
        return 0;
    };
    let dword = (byte - start) / 4;
    bindings
        .iter()
        .filter(|binding| {
            binding.root == RootKind::Table
                && u32::from(binding.slot) == table
                && binding.table_offset <= dword
        })
        .max_by_key(|binding| binding.table_offset)
        .map_or(0, |binding| binding.stride)
}

/// The dwords of the buffer `view` shows, a buffer for reading read raw
/// whose binding gives its elements `stride` bytes, more than one, padded
/// with zeros to a whole number of elements of at least the bytes the
/// harness makes a buffer of, so that the view shows every byte the records
/// of its descriptor reach; any other's as they are.
fn whole_elements(view: &HeapView<'_>, stride: u32) -> Vec<u32> {
    let Held::Buffer(seen, dwords) = view.held else {
        return Vec::new();
    };
    let laid = !view.writable && matches!(seen, BufferView::Raw | BufferView::Structured(_));
    let mut padded = dwords.to_vec();
    if laid && stride > 1 {
        let bytes = (4 * dwords.len()).max(crate::lower::card::VIEW_BYTES);
        let whole = bytes.next_multiple_of(stride as usize);
        padded.resize(whole.div_ceil(4), 0);
    }
    padded
}

/// The bindings of the compute program `container` holds.
///
/// # Panics
///
/// Panics when it holds none.
fn compute_bindings(container: &[u8]) -> Vec<Binding> {
    let parsed = Container::parse(container).unwrap();
    let part = parsed
        .part(Tag::DXIL)
        .or_else(|| parsed.part(Tag::ACCC))
        .unwrap();
    native::programs(part)
        .unwrap()
        .into_iter()
        .find(|program| program.stage == Stage::Cs)
        .unwrap()
        .bindings
}

/// The low dword of `value`.
fn low(value: u64) -> u32 {
    u32::try_from(value & 0xFFFF_FFFF).unwrap()
}

/// The bits 32 to 47 of `value`.
fn high(value: u64) -> u32 {
    u32::try_from(value >> 32 & 0xFFFF).unwrap()
}

/// The byte each table of `program` starts at in the heap, by its root
/// slot, as `user` gives its words and `roots` the tables' lists: a table
/// word itself, or for a table read through its list, its first entry's
/// list word's slot.
fn table_starts(
    program: &HostProgram,
    user: &[u32],
    roots: &[RootBuffer<'_>],
) -> BTreeMap<u32, u32> {
    let lists = roots
        .iter()
        .find(|root| root.kind == RootView::Srv && root.register == LISTS_SLOT)
        .map_or(&[][..], |root| root.dwords);
    let mut starts = BTreeMap::new();
    for word in &program.user_words {
        let value = user.get(word.index as usize).copied().unwrap_or(0);
        let start = match word.kind {
            WordKind::Table => value,
            WordKind::Host(HostWord::TableList) => {
                lists.get((value >> 5) as usize).copied().unwrap_or(0) << 5
            }
            _ => continue,
        };
        starts.insert(word.slot, start);
    }
    starts
}

/// The user data of the form `recorded` reading records, from the data
/// `user` gives the form `today` without them: each word `today` reads too
/// the value `user` gives it there, each table's place in the image the
/// byte `starts` gives it, and the copies run's base, the fed heap's start
/// and bytes and the image's slots as `title` lays them out.
fn recorded_user(
    (today, recorded): (&HostProgram, &HostProgram),
    user: &[u32],
    (starts, title): (&BTreeMap<u32, u32>, &Title),
) -> Vec<u32> {
    let mut data = vec![0; recorded.finished.user_dwords as usize];
    for word in &recorded.user_words {
        let value = match word.kind {
            WordKind::Host(HostWord::TableRecords) => starts.get(&word.slot).copied().unwrap_or(0),
            WordKind::Host(HostWord::CopiesBase) => title.base,
            WordKind::Host(HostWord::FedStart) => low(FED_START >> FED_START_SHIFT),
            WordKind::Host(HostWord::FedLength) => title.fed_bytes(),
            WordKind::Host(HostWord::ImageSlots) => title.slots(),
            kind => today
                .user_words
                .iter()
                .find(|known| {
                    known.kind == kind && known.slot == word.slot && known.dword == word.dword
                })
                .and_then(|known| user.get(known.index as usize))
                .copied()
                .unwrap_or(0),
        };
        if let Some(place) = data.get_mut(word.index as usize) {
            *place = value;
        }
    }
    data
}

/// The root views of `program`, reading records, in the order its root
/// signature takes them: the image and the directory of `title`, the fault
/// list `faults`, and the others `given` names.
fn recorded_roots<'a>(
    program: &HostProgram,
    given: &[RootBuffer<'a>],
    (title, faults): (&'a Title, &'a [u32]),
) -> Vec<RootBuffer<'a>> {
    root_views(program)
        .into_iter()
        .map(|(kind, register)| {
            let dwords = match (kind, register) {
                (RootView::Srv, IMAGE_SLOT) => &title.image[..],
                (RootView::Srv, DIRECTORY_SLOT) => &title.directory[..],
                (RootView::Uav, FAULTS_SLOT) => faults,
                _ => given
                    .iter()
                    .find(|root| root.kind == kind && root.register == register)
                    .map_or(&[][..], |root| root.dwords),
            };
            RootBuffer {
                kind,
                register,
                dwords,
            }
        })
        .collect()
}

/// Runs the translations the runtime makes of the console program `short`
/// without records and reading buffers through their records, each with
/// the gates pass as `gates` says, over the views, samplers, root views and
/// groups of `inputs`, every buffer read through a record padded to whole
/// elements for both, the second with the user data the first's words give
/// it, its title memory laid out over the views by [`Title::over`], each
/// copy's view in the run with its twin for reading [`ADDRESS_RUN`] slots
/// past it, the image, directory and fault list bound and each entry it
/// reads only
/// through a record that reads by address shown a decoy; holds what they
/// write to `rule` and the second to no page reached without a copy.
/// Skipped without the game's archive or a card whose waves have 32 lanes.
///
/// # Panics
///
/// Panics when a form does not translate, the second reads no records, it
/// reaches a page without a copy, or the two write otherwise than `rule`
/// allows.
#[expect(
    clippy::print_stdout,
    reason = "the card time of each form is the test's record of what records cost"
)]
pub(crate) fn records_alike(short: &str, inputs: &Inputs<'_>, (rule, gates): (Rule, Gates)) {
    let Some(container) = console(short) else {
        return;
    };
    let Some(mut gpu) = gpus_of_wave(CARD_WAVE).into_iter().last() else {
        return;
    };
    let today = translate(&container, &gates.applied(card_options()))
        .unwrap_or_else(|error| panic!("{short} does not translate: {error}"));
    let recorded = translate(&container, &gates.applied(record_options()))
        .unwrap_or_else(|error| panic!("{short} does not translate with records: {error}"));
    assert!(
        recorded.finished.root_srvs.contains(&IMAGE_SLOT),
        "{short} reads no records"
    );
    let starts = table_starts(&today, inputs.user, inputs.roots);
    let bindings = compute_bindings(&container);
    let stride = |slot| slot_stride(&bindings, &starts, slot);
    let padded: Vec<Vec<u32>> = inputs
        .views
        .iter()
        .map(|view| whole_elements(view, stride(view.slot)))
        .collect();
    let shown: Vec<HeapView<'_>> = inputs
        .views
        .iter()
        .zip(&padded)
        .map(|(view, dwords)| match view.held {
            Held::Buffer(seen, _) => HeapView {
                held: Held::Buffer(seen, dwords),
                ..*view
            },
            _ => *view,
        })
        .collect();
    let plain = Inputs {
        views: &shown,
        ..*inputs
    };
    let inputs = &plain;
    let title = Title::over(inputs.views, stride);
    let decoys = title.decoys(&recorded, &starts);
    let decoyed: Vec<Vec<u32>> = inputs
        .views
        .iter()
        .map(|view| match view.held {
            Held::Buffer(_, dwords) => vec![DECOY; dwords.len()],
            _ => Vec::new(),
        })
        .collect();
    let mut views: Vec<HeapView<'_>> = inputs
        .views
        .iter()
        .zip(&decoyed)
        .map(|(view, decoy)| match view.held {
            Held::Buffer(seen, _) if decoys.contains(&view.slot) => HeapView {
                held: Held::Buffer(seen, decoy),
                ..*view
            },
            _ => *view,
        })
        .collect();
    let (copied, unread) = title.run_views();
    views.extend(copied);
    let faults = vec![0; FAULT_DWORDS as usize];
    let roots = recorded_roots(&recorded, inputs.roots, (&title, &faults));
    let user = recorded_user((&today, &recorded), inputs.user, (&starts, &title));
    let switched = Inputs {
        user: &user,
        views: &views,
        roots: &roots,
        unread: &unread,
        ..*inputs
    };
    let (before, plain) = run(&mut gpu, &today, &today.finished.container, inputs);
    let (mut after, through) = run(&mut gpu, &recorded, &recorded.finished.container, &switched);
    let uavs = &recorded.finished.root_uavs;
    let at = after.outputs.len() - uavs.len()
        + uavs
            .iter()
            .position(|&register| register == FAULTS_SLOT)
            .unwrap();
    let (recorded_faults, _) = after.outputs.remove(at);
    assert!(
        recorded_faults.iter().all(|&byte| byte == 0),
        "{short} reached a page without a copy"
    );
    println!(
        "{short}: without records {:.3} ms, through records {:.3} ms on the card, {} views decoyed",
        milliseconds(plain),
        milliseconds(through),
        decoys.len()
    );
    if let Err(why) = compare(&before, &after, rule) {
        panic!("{short}: reading through records writes otherwise: {why}");
    }
}

/// A raw view of `dwords` at `slot`, written when `writable`.
pub(crate) const fn raw(slot: u32, dwords: &[u32], writable: bool) -> HeapView<'_> {
    HeapView {
        slot,
        writable,
        held: Held::Buffer(BufferView::Raw, dwords),
    }
}

/// The program `source` compiled for `profile` by the PC's shader
/// compiler; none without one.
///
/// # Panics
///
/// Panics when the compiler refuses the program.
pub(crate) fn compiled(source: &str, profile: &str) -> Option<Vec<u8>> {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let compiler = ravana_d3d::pc_compiler()?;
    let number = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let folder = std::env::temp_dir().join(format!(
        "ravana-programs-replace-{}-{number}",
        std::process::id()
    ));
    std::fs::create_dir_all(&folder).ok()?;
    let input = folder.join("program.hlsl");
    let output = folder.join("program.dxil");
    std::fs::write(&input, source).ok()?;
    let ran = std::process::Command::new(compiler)
        .args([
            "-T",
            profile,
            "-E",
            "main",
            "-HV",
            "2021",
            "-O3",
            "-Qstrip_debug",
            "-Fo",
        ])
        .arg(&output)
        .arg(&input)
        .output()
        .ok()?;
    assert!(
        ran.status.success(),
        "{}",
        String::from_utf8_lossy(&ran.stderr)
    );
    let program = std::fs::read(&output).ok();
    let _ = std::fs::remove_dir_all(&folder);
    program
}

/// The replacement of a program writing `value` to the dword its user
/// data's dword 6 gives the byte of, in the root view at `u1` of space 1.
fn writing(value: u32) -> String {
    format!(
        r"
cbuffer UserData : register(b0, space0) {{ uint4 user[2]; }};
RWByteAddressBuffer written : register(u1, space1);
[numthreads(64, 1, 1)]
void main()
{{
    written.Store(user[1].z, {value}u);
}}
"
    )
}

/// The mechanism on the card: a console program storing 7 through its
/// root view, translated as the runtime translates it, which reads the
/// byte the view begins before the title's address from its user data's
/// dword 6, and a replacement of Ravana's own storing the same at that
/// byte, write the same under the translation's root signature; a
/// replacement storing 8 is told apart, with how many dwords differ.
/// Skipped without the PC's shader compiler or a card whose waves have 32
/// lanes.
#[test]
fn a_replacement_runs_in_its_translations_place() {
    let data = build(&[(Tag::ACCC, &fspx(&storing(), true))]);
    let translation = translate(&data, &card_options()).unwrap();
    assert_eq!(
        translation.interface(),
        "user data b0 space0 7 dwords [6:RootViewSkew/1/0]; constant buffers b space1 []; raw views t space1 []; raw views u space1 [1]; structures t space1 []; ordered views from u0 of spaces []; samplers none space0 []"
    );
    let (Some(same), Some(other)) = (
        compiled(&writing(7), "cs_6_6"),
        compiled(&writing(8), "cs_6_6"),
    ) else {
        return;
    };
    let Some(mut gpu) = gpus_of_wave(CARD_WAVE).into_iter().last() else {
        return;
    };
    let (_, replacement) = read("0123456789abcdef.compute.dxil", same, String::new()).unwrap();
    assert_eq!(undeclared(&translation, &replacement), None);
    let (_, wrong) = read("0123456789abcdef.compute.dxil", other, String::new()).unwrap();
    let start = [0_u32; 16];
    let user = [0, 0, 0, 0, 0, 0, 12];
    let inputs = Inputs {
        user: &user,
        roots: &[RootBuffer {
            kind: RootView::Uav,
            register: 1,
            dwords: &start,
        }],
        groups: [1, 1, 1],
        ..Inputs::default()
    };
    let (translated, _) = run(
        &mut gpu,
        &translation,
        &translation.finished.container,
        &inputs,
    );
    let (replaced, _) = run(&mut gpu, &translation, &replacement.container, &inputs);
    let (otherwise, _) = run(&mut gpu, &translation, &wrong.container, &inputs);
    let mut expected = [0_u32; 16];
    expected[3] = 7;
    let bytes: Vec<u8> = expected
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .collect();
    assert_eq!(translated.outputs, [(bytes, Element::Word)]);
    assert_eq!(compare(&translated, &replaced, Rule::Exact), Ok(()));
    assert_eq!(
        compare(&translated, &otherwise, Rule::Exact),
        Err(String::from(
            "output 0: 1 of 16 elements differ, the first at byte 12: 0x7 against 0x8"
        ))
    );
}

/// Every built-in replacement meets the translation the runtime makes of
/// its program from the game's archive: the interface it was written
/// against is the one that translation declares, it binds nothing more and
/// runs the translation's group, so a change to what translations declare
/// fails here rather than leaving the replacement out of every start.
/// Skipped without the game's archive.
#[test]
fn built_in_replacements_meet_their_translations() {
    for entry in super::BUILT_IN {
        let Some(container) = console(entry.0) else {
            return;
        };
        let translation = translate(&container, &card_options())
            .unwrap_or_else(|error| panic!("{} does not translate: {error}", entry.0));
        let (_, replacement) = read_built_in(entry).unwrap();
        assert_eq!(
            other_interface(&translation, &replacement),
            None,
            "{}",
            entry.0
        );
        assert_eq!(undeclared(&translation, &replacement), None, "{}", entry.0);
        assert_eq!(other_group(&translation, &replacement), None, "{}", entry.0);
    }
}

/// Every built-in variant is the one the sun shadow's paired pixels off
/// ask for its program, and meets the translation the runtime then makes
/// of that program from the game's archive: the interface it was written
/// against is the one that translation declares, it binds nothing more and
/// runs the translation's group. Skipped without the game's archive.
#[test]
fn built_in_variants_meet_their_translations() {
    let mut options = card_options();
    options.switches.shadow_pairs_off = true;
    for (define, entry) in super::VARIANTS {
        assert_eq!(
            super::variant(&options, entry.0),
            Some(*define),
            "{}",
            entry.0
        );
        let Some(container) = console(entry.0) else {
            return;
        };
        let translation = translate(&container, &options)
            .unwrap_or_else(|error| panic!("{} does not translate: {error}", entry.0));
        let (_, replacement) = read_built_in(entry).unwrap();
        assert_eq!(
            other_interface(&translation, &replacement),
            None,
            "{}",
            entry.0
        );
        assert_eq!(undeclared(&translation, &replacement), None, "{}", entry.0);
        assert_eq!(other_group(&translation, &replacement), None, "{}", entry.0);
    }
}

/// Floats compare within their units in the last place, NaNs alike and
/// zeros of either sign alike; halves by their own bits; anything else
/// exactly.
#[test]
fn floats_compare_within_their_units() {
    assert!(near(0x3F80_0000, 0x3F80_0001, 32, 1));
    assert!(!near(0x3F80_0000, 0x3F80_0002, 32, 1));
    assert!(near(0x7FC0_0000, 0x7F80_0001, 32, 0));
    assert!(!near(0x7F80_0000, 0x7F80_0001, 32, 4));
    assert!(near(0x8000_0000, 0, 32, 0));
    assert!(!near(0xBF80_0000, 0x3F80_0000, 32, 4));
    assert!(near(0x3C00, 0x3C01, 16, 1));
    assert!(near(0x7E00, 0x7C01, 16, 0));
    let words = |values: &[u32]| Written {
        outputs: vec![(
            values
                .iter()
                .flat_map(|value| value.to_le_bytes())
                .collect(),
            Element::Word,
        )],
    };
    let a = words(&[0x3F80_0000, 5]);
    let b = words(&[0x3F80_0001, 5]);
    assert_eq!(compare(&a, &b, Rule::Floats(1)), Ok(()));
    assert!(compare(&a, &b, Rule::Exact).is_err());
}

/// What the translation the runtime makes declares, for each short hash
/// `RAVANA_SHOW_KEYS` lists, comma-separated: its interface line printed,
/// and its container and the console's saved to the folder
/// `RAVANA_SHOW_SAVE` names as `<short>.compute.dxil` and
/// `<short>.compute.cdxil`, for a replacement to be written against.
/// Skipped without the game's archive or either switch.
#[test]
#[ignore = "a tool: run with --ignored and the two switches"]
#[expect(
    clippy::print_stdout,
    reason = "the interface lines are the tool's output"
)]
fn shows_translations() {
    let (Ok(keys), Ok(folder)) = (
        std::env::var("RAVANA_SHOW_KEYS"),
        std::env::var("RAVANA_SHOW_SAVE"),
    ) else {
        return;
    };
    let folder = std::path::Path::new(&folder);
    std::fs::create_dir_all(folder).unwrap();
    for short in keys
        .split(',')
        .map(str::trim)
        .filter(|short| !short.is_empty())
    {
        let Some(container) = console(short) else {
            println!("{short}: not in the archive");
            continue;
        };
        let translation = translate(&container, &card_options()).unwrap();
        println!("{short}: {}", translation.interface());
        std::fs::write(
            folder.join(format!("{short}.compute.dxil")),
            &translation.finished.container,
        )
        .unwrap();
        std::fs::write(folder.join(format!("{short}.compute.cdxil")), &container).unwrap();
    }
}

/// The card's time to make the pipeline of each program whose container's
/// short BLAKE3 hash, its first 16 hex digits, the file `RAVANA_TIME_LIST`
/// names lists, one at the start of each line, translated as the runtime
/// translates it with the skips kept and without: each translation's null
/// slot moved down one from the last so that no driver cache holds it,
/// both made in turn, `RAVANA_TIME_ROUNDS` rounds or 1. Prints each
/// program's sizes and times and the totals. Skipped without the game's
/// archive, the list or a card whose waves have 32 lanes.
#[test]
#[ignore = "a tool: run with --ignored, RAVANA_GAME_DIR and RAVANA_TIME_LIST"]
#[expect(clippy::print_stdout, reason = "the times are the tool's output")]
fn times_pipelines_with_skips_kept() {
    let Ok(list) = std::env::var("RAVANA_TIME_LIST") else {
        return;
    };
    let Some(data) = game_archive() else {
        return;
    };
    let Some(gpu) = gpus_of_wave(CARD_WAVE).into_iter().last() else {
        return;
    };
    let wanted: BTreeSet<String> = std::fs::read_to_string(&list)
        .unwrap()
        .lines()
        .filter_map(|line| line.split_whitespace().find(|word| word.len() == 16))
        .map(str::to_owned)
        .collect();
    let rounds: u32 = std::env::var("RAVANA_TIME_ROUNDS")
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or(1);
    let mut seen = BTreeSet::new();
    let mut salt = 0;
    let mut totals = [Duration::ZERO; 2];
    let mut sizes = [0_usize; 2];
    for container in archive::records(data).filter_map(|record| record.unpack().ok()) {
        let short = blake3::hash(&container).to_hex()[..16].to_string();
        if !wanted.contains(&short) || !seen.insert(short.clone()) {
            continue;
        }
        let mut times = [Duration::ZERO; 2];
        let mut made = [0_usize; 2];
        for _ in 0..rounds {
            for (form, kept) in [false, true].into_iter().enumerate() {
                salt += 1;
                let mut options = card_options();
                options.ladder.skips_kept = kept;
                options.host.null_slot = NULL_SLOT - salt;
                let translation = translate(&container, &options).unwrap();
                let (parameters, samplers) = layout(&translation);
                let began = std::time::Instant::now();
                let program = ComputeProgram::from_dxil_sampled(
                    &gpu,
                    &translation.finished.container,
                    &parameters,
                    &samplers,
                    true,
                );
                times[form] += began.elapsed();
                assert!(program.is_ok(), "{short} is refused by the card");
                made[form] = translation.finished.container.len();
            }
        }
        println!(
            "{short} {} {} bytes, {:.1} {:.1} ms",
            made[0],
            made[1],
            milliseconds(times[0]) / f64::from(rounds),
            milliseconds(times[1]) / f64::from(rounds)
        );
        for form in 0..2 {
            totals[form] += times[form];
            sizes[form] += made[form];
        }
    }
    println!(
        "{} programs: {} against {} bytes, {:.0} against {:.0} ms a round",
        seen.len(),
        sizes[0],
        sizes[1],
        milliseconds(totals[0]) / f64::from(rounds),
        milliseconds(totals[1]) / f64::from(rounds)
    );
}
