//! The replacements' card harness: a program's translation and its
//! replacement run on the card over the same inputs, each over copies of
//! its own, what each wrote compared and the card time each took; the
//! console's programs read from the game's shader archive where
//! `RAVANA_GAME_DIR` names the dump, translated as the runtime translates
//! them on a card capping its view heap; and the mechanism's own test, a
//! console program made here, run against a replacement doing what it
//! does and one doing otherwise.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;

use ravana_d3d::{
    ComputeProgram, DescriptorHeap, Gpu, RootParameter as Root, RootView, SamplerHeap,
    SamplerState, StaticSampler as HostSampler, TexelFormat, Timestamps,
};

use super::{
    NULL_SLOT, Replacement, TITLE_SLOTS, built_in, other_group, other_interface, read,
    read_built_in, undeclared,
};
use crate::archive;
use crate::container::Tag;
use crate::container::tests::build;
use crate::emit::binding::ROOT_SPACE;
use crate::emit::switches::{host_float, ladder_switches, lower_switches};
use crate::emit::translate::tests::{fspx, storing};
use crate::emit::translate::{HostProgram, Options, translate};
use crate::lift;
use crate::lower::card::{HeapView, Held, Resource, dwords_of, filled, gpus_of_wave, resource};
use crate::lower::options::HostFacts;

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
        if !view.writable {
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

/// A raw view of `dwords` at `slot`, written when `writable`.
pub(crate) const fn raw(slot: u32, dwords: &[u32], writable: bool) -> HeapView<'_> {
    HeapView {
        slot,
        writable,
        held: Held::Buffer(ravana_d3d::BufferView::Raw, dwords),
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
    let wanted: std::collections::BTreeSet<String> = std::fs::read_to_string(&list)
        .unwrap()
        .lines()
        .filter_map(|line| line.split_whitespace().find(|word| word.len() == 16))
        .map(str::to_owned)
        .collect();
    let rounds: u32 = std::env::var("RAVANA_TIME_ROUNDS")
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or(1);
    let mut seen = std::collections::BTreeSet::new();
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
