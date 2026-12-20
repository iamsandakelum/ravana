//! Translating a console container: the native program its `DXIL` part
//! holds, else its `ACCC` part, the first of a stage the translation
//! takes, the screen effects left out that it draws taken out of its code,
//! readied by the front end and emitted with the container's signatures,
//! on the ladder's other forms where the first emission is stuck. A
//! program that comes out needing waves of 64 lanes on a host whose waves
//! have 32 is refused.

use std::collections::BTreeSet;

use crate::ShaderError;
use crate::container::{Container, Tag};
use crate::dxil::container::Kind;
use crate::emit::EmitError;
use crate::emit::binding::{StructureView, UserWord, WordKind};
use crate::emit::console_signature::{self, ConsoleSignatures};
use crate::emit::early_depth::{EARLY_DEPTH, EarlyDepth};
use crate::emit::exports::by_export;
use crate::emit::ladder::{Emitted, Ladder, Rung};
use crate::emit::named::{bounded_fog_tiles, shadow_pairs_off, whole_mesh_records};
use crate::emit::program::Finished;
use crate::emit::quad_mask::give_position;
use crate::emit::samplers::StaticSampler;
use crate::emit::screen_effects::{self, EffectsLeftOut};
use crate::emit::switches::LadderSwitches;
use crate::front::FrontError;
use crate::lift::{self, Lift, Lifted, Outcome};
use crate::lower::meshes::MESH_TALLY;
use crate::lower::options::{HostFacts, LowerModes, LowerSwitches, NodeTests};
use crate::lower::word_views::word_view;
use crate::lower::{LowerInput, LowerOutput, Refusal, lower};
use crate::native::{self, Stage};
use crate::prepare::{Prepared, prepare, prepare_form};
use crate::trace::View;

/// Why a container whose program part holds no program of a stage the
/// translation takes is refused.
pub const NO_STAGE: &str = "a container without a vertex, pixel, compute or mesh program";

/// Why a program that needs waves of 64 lanes on a host whose waves have
/// 32 is refused.
pub const NO_WAVE32: &str = "no wave32 lowering for this wave64 program";

/// Why a container with neither a `DXIL` nor an `ACCC` part is malformed.
const NO_PART: &str = "no DXIL part";

/// What a translation is told besides the container: the host it is for
/// and the switches in force, each read once by the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Options {
    /// The host the program is translated for.
    pub host: HostFacts,
    /// The lowering's switches.
    pub switches: LowerSwitches,
    /// The ladder's switches.
    pub ladder: LadderSwitches,
}

/// A translated program and what the host binds for it.
#[derive(Debug, Clone, PartialEq)]
pub struct HostProgram {
    /// Its stage.
    pub kind: Kind,
    /// The PC program, its root views and the wave size it needs.
    pub finished: Finished,
    /// The words of user data it reads, by index.
    pub user_words: Vec<UserWord>,
    /// The four console words of each immediate sampler, by slot.
    pub sampler_words: Vec<[u32; 4]>,
    /// Those samplers as the host declares them, comparing where the
    /// program compares.
    pub static_samplers: Vec<StaticSampler>,
    /// The table descriptors a root constant indexes, whose heap index
    /// the host works out when it binds the draw.
    pub views: Vec<View>,
    /// The structure views its ray queries trace, by register.
    pub structures: Vec<StructureView>,
    /// What the lift did to it, where it is listed and the lift was on.
    pub lift: Option<Lifted>,
    /// The entries of its tables, by root slot and number, whose constant
    /// buffers it reads as root constant views, the `k`-th at register
    /// [`crate::emit::binding::TABLE_CBVS`] plus `k`, which the host binds
    /// at the constants' address.
    pub listed: Vec<(u8, u32)>,
    /// The entries of its tables, by root slot and number, sorted, whose
    /// word in their table's list its code reads, at
    /// [`crate::emit::binding::LISTS_SLOT`]: none where they are not known,
    /// as for code a replacement put in place, whose lists then hold every
    /// word.
    pub list_reads: Option<Vec<(u8, u32)>>,
    /// The entries of its tables, by root slot and number, sorted, whose
    /// buffers its code reads through their records in the image at
    /// [`crate::emit::binding::IMAGE_SLOT`] and whose views it reads
    /// nowhere else: each entry's list word is read only where its record
    /// does not read by address, so a record that does needs none.
    pub record_reads: Vec<(u8, u32)>,
    /// The entries of its tables, by root slot and number, sorted, whose
    /// textures its code reads through their records in the image at
    /// [`crate::emit::binding::IMAGE_SLOT`] and whose views it reads
    /// nowhere else: each entry's list word is read only where its record
    /// names no view, so a record naming an image handle needs none.
    pub image_reads: Vec<(u8, u32)>,
    /// What leaving screen effects out did to it, where it draws one of
    /// those left out.
    pub effects: Option<EffectsLeftOut>,
}

impl HostProgram {
    /// What it declares, as one line: the dwords of user data with what
    /// each word it reads holds, `index:kind/root parameter/dword`; the
    /// title's root views by kind; the host top levels of its ray queries;
    /// the spaces of its ordered views; and its immediate samplers, each
    /// `slot:` its four console words in hexadecimal, `/compare` after
    /// those of one that compares.
    pub fn interface(&self) -> String {
        let finished = &self.finished;
        let list = |registers: &[u32]| {
            registers
                .iter()
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(",")
        };
        let words: Vec<String> = self
            .user_words
            .iter()
            .map(|word| {
                let kind = match word.kind {
                    WordKind::Constants => String::from("constant"),
                    WordKind::Table => String::from("table"),
                    WordKind::Host(host) => format!("{host:?}"),
                };
                format!("{}:{kind}/{}/{}", word.index, word.slot, word.dword)
            })
            .collect();
        let spaces: Vec<u32> = finished.ordered.iter().map(|table| table.space).collect();
        let samplers = match finished.samplers {
            0 => String::from("none"),
            count => format!("s0 to s{}", count - 1),
        };
        let sampler_words: Vec<String> = self
            .sampler_words
            .iter()
            .enumerate()
            .map(|(slot, [first, second, third, fourth])| {
                let compares = u32::try_from(slot)
                    .ok()
                    .and_then(|slot| 1_u64.checked_shl(slot))
                    .is_some_and(|bit| finished.comparisons & bit != 0);
                let mark = if compares { "/compare" } else { "" };
                format!("{slot}:{first:08x}/{second:08x}/{third:08x}/{fourth:08x}{mark}")
            })
            .collect();
        format!(
            "user data b0 space0 {} dwords [{}]; constant buffers b space1 [{}]; raw views t space1 [{}]; raw views u space1 [{}]; structures t space1 [{}]; ordered views from u0 of spaces [{}]; samplers {samplers} space0 [{}]",
            finished.user_dwords,
            words.join(" "),
            list(&finished.root_cbvs),
            list(&finished.root_srvs),
            list(&finished.root_uavs),
            list(&finished.structures),
            list(&spaces),
            sampler_words.join(" "),
        )
    }
}

/// Why a container is not translated.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TranslateError {
    /// It is no container, or its parts contradict themselves.
    #[error(transparent)]
    Container(#[from] ShaderError),
    /// The front end cannot take its program.
    #[error(transparent)]
    Front(#[from] FrontError),
    /// Its signatures declare what the translation does not take.
    #[error(transparent)]
    Signatures(#[from] EmitError),
    /// The lowering refuses its program.
    #[error(transparent)]
    Refused(#[from] Refusal),
}

/// Translates the console container `data` for the host and switches
/// `options` give.
///
/// # Errors
///
/// Returns why the container cannot be read, the front end's error, a
/// signature the translation does not take, or the lowering's refusal.
pub fn translate(data: &[u8], options: &Options) -> Result<HostProgram, TranslateError> {
    translate_ranked(data, options).0
}

/// Translates the console container `data` as [`translate`] does, with the
/// rung of the ladder its program was emitted on, none where the ladder was
/// not reached.
pub fn translate_ranked(
    data: &[u8],
    options: &Options,
) -> (Result<HostProgram, TranslateError>, Option<Rung>) {
    translate_lifted(data, options, Lift::Off)
}

/// Translates the console container `data` as [`translate_ranked`] does,
/// with `lift` deciding whether a listed program's walks become host ray
/// queries. A listed program whose lifted form fails a check, its front or
/// its lowering is translated with its walks, the reason noted; while the
/// structures are not built, with its walks' roots the constant
/// the lowering's `unbuilt_root` gives, where that form is made.
pub fn translate_lifted(
    data: &[u8],
    options: &Options,
    lift: Lift,
) -> (Result<HostProgram, TranslateError>, Option<Rung>) {
    match readied(data, options) {
        Ok(Readied {
            container,
            program,
            prepared,
            signatures,
            effects,
        }) => {
            let options = &for_program(options, lift::key(data));
            let ladder = Ladder {
                native: &program,
                signatures: &signatures,
                options,
                digest: container.digest,
                key: lift::key(data),
                accc_only: container.part(Tag::DXIL).is_none(),
                modes: LowerModes {
                    word_view: word_view(lift::key(data), options.switches.tile_words),
                    rounded_points: options.switches.rounded_points,
                    skips_kept: options.ladder.skips_kept,
                    ..LowerModes::default()
                },
            };
            let mut kept = None;
            if lift == Lift::On {
                match lift::lifted(lift::key(data), &prepared, &options.switches) {
                    Outcome::Unlisted => {}
                    Outcome::Kept(why) => kept = Some(why),
                    Outcome::Lifted(form, walks) => {
                        match form_run(&ladder, &program, &prepared, form) {
                            Ok((mut made, rung)) => {
                                made.lift =
                                    Some(Lifted::Walks(u32::try_from(walks).unwrap_or(u32::MAX)));
                                made.effects = effects;
                                return (Ok(made), Some(rung));
                            }
                            Err(why) => kept = Some(why),
                        }
                    }
                }
            }
            if let Some(root) = crate::lower::unbuilt_root(options.switches.node_tests)
                && let Some(form) = lift::rooted(lift::key(data), &prepared, root)
                && let Ok((mut made, rung)) = form_run(&ladder, &program, &prepared, form)
            {
                made.lift = kept.map(Lifted::Kept);
                made.effects = effects;
                return (Ok(made), Some(rung));
            }
            let (result, rung) = ladder.run(&prepared);
            let result = result.map(|mut made| {
                made.lift = kept.map(Lifted::Kept);
                made.effects = effects;
                made
            });
            (result.map_err(Into::into), Some(rung))
        }
        Err(error) => (Err(error), None),
    }
}

/// `options` for the program of key `key`: where node tests miss, as the
/// title's structures are not built, a program of shadow rays meets the
/// stand-in occluder instead.
fn for_program(options: &Options, key: u64) -> Options {
    let mut own = *options;
    if own.switches.node_tests == NodeTests::Missed && crate::lower::shadow_rays(key) {
        own.switches.node_tests = NodeTests::Occluded;
    }
    own
}

/// The ladder's program of `form`, an edited form of `program` readied as
/// `prepared`, its walks lifted or their roots made constant, with its
/// rung; why not where its front, its proofs of per-lane resource loops or
/// its lowering fail.
fn form_run(
    ladder: &Ladder<'_>,
    program: &native::Program,
    prepared: &Prepared,
    form: crate::front::ir::Program,
) -> Result<(HostProgram, Rung), String> {
    let empty = BTreeSet::new();
    let formed = prepare_form(program, form, &empty, &empty)
        .map_err(|error| format!("the lifted form: {error}"))?;
    if !lift::loops_kept(prepared, &formed) {
        return Err(String::from(
            "a per-lane resource loop proven with the walks is not proven with the queries",
        ));
    }
    let (result, rung) = ladder.run(&formed);
    result
        .map(|made| (made, rung))
        .map_err(|refusal| format!("the lowering: {refusal}"))
}

/// A container readied for its translation.
#[derive(Debug)]
struct Readied<'a> {
    /// The container.
    container: Container<'a>,
    /// Its program, as changed for the translation.
    program: native::Program,
    /// The program readied by the front end.
    prepared: Prepared,
    /// Its signatures.
    signatures: ConsoleSignatures,
    /// What leaving screen effects out did to the program, where it draws
    /// one of those left out.
    effects: Option<EffectsLeftOut>,
}

/// The program a translation of `container` takes: the first of a stage
/// the translation takes in its `DXIL` part, else in its `ACCC` part.
///
/// # Errors
///
/// Returns why the part cannot be read, or that it holds no such program.
fn program_of(container: &Container<'_>) -> Result<native::Program, TranslateError> {
    let part = container
        .part(Tag::DXIL)
        .or_else(|| container.part(Tag::ACCC))
        .ok_or(ShaderError::Malformed(NO_PART))?;
    native::programs(part)?
        .into_iter()
        .find(|program| kind_of(program.stage).is_some())
        .ok_or_else(|| {
            Refusal {
                offset: 0,
                reason: NO_STAGE,
            }
            .into()
        })
}

/// The program a translation of the container `data` takes, as its console
/// code has it; none where the container does not read or holds none.
pub(crate) fn translated_program(data: &[u8]) -> Option<native::Program> {
    program_of(&Container::parse(data).ok()?).ok()
}

/// The container `data` holds, its program, the program readied by the
/// front end and its signatures; where `options` leave out screen effects
/// the program draws, its code draws none of them where it holds the words
/// the table gives, what was done noted; where they take mesh records
/// whole, the tessellation pass stores them so, where they bound the fog's
/// tiles, its tile classifier appends none past its grid, where they turn
/// the sun shadow's paired pixels off, the raster classification's two
/// passes give no tile the paired-pixel class of its pair, a pixel
/// program's exports take the forms `options` give the render targets they
/// write, and where they ask for a pixel program's quad-mask form, its
/// signature reads the position in the row they give where it reads none.
///
/// # Errors
///
/// Returns why the container cannot be read, the front end's error, a
/// signature the translation does not take, or a quad-mask form whose
/// position row holds another input.
fn readied<'a>(data: &'a [u8], options: &Options) -> Result<Readied<'a>, TranslateError> {
    let container = Container::parse(data)?;
    let mut program = program_of(&container)?;
    let effects = screen_effects::leave_out(&mut program, options.switches.effects_out);
    if options.switches.mesh_records {
        whole_mesh_records(lift::key(data), &mut program);
    }
    if options.switches.fog_tile_bounds {
        bounded_fog_tiles(lift::key(data), &mut program);
    }
    if options.switches.shadow_pairs_off {
        shadow_pairs_off(lift::key(data), &mut program);
    }
    let exports = options.switches.colour_exports;
    if program.stage == Stage::Ps
        && !exports.full()
        && let Ok(read) = signatures_of(&container, program.stage)
    {
        program.export_as(by_export(&read.outputs, exports));
    }
    let prepared = prepare(&program)?;
    let mut signatures = signatures_of(&container, program.stage)?;
    if let Some(row) = options.switches.quad_mask
        && program.stage == Stage::Ps
    {
        give_position(&mut signatures, row).map_err(|reason| Refusal { offset: 0, reason })?;
    }
    Ok(Readied {
        container,
        program,
        prepared,
        signatures,
        effects,
    })
}

/// The kind of program a native program of `stage` translates to; none
/// for a stage the translation does not take.
const fn kind_of(stage: Stage) -> Option<Kind> {
    match stage {
        Stage::Vs => Some(Kind::Vertex),
        Stage::Ps => Some(Kind::Pixel),
        Stage::Cs => Some(Kind::Compute),
        Stage::Ms => Some(Kind::Mesh),
        _ => None,
    }
}

/// The signatures `container` gives a program of `stage`: a compute
/// program has none.
///
/// # Errors
///
/// Returns why an element is refused, or why a part is malformed.
fn signatures_of(container: &Container<'_>, stage: Stage) -> Result<ConsoleSignatures, EmitError> {
    match kind_of(stage) {
        Some(kind @ (Kind::Vertex | Kind::Pixel | Kind::Mesh)) => {
            console_signature::read(container, kind)
        }
        _ => Ok(ConsoleSignatures::default()),
    }
}

/// One emission of `program`, readied as `prepared`, with `signatures`, in
/// `modes`, its container's key `key`: the early test a pixel program is
/// given decided, never for a quad-mask form, the lowering and its host
/// program, the decision and what a mesh program made of its counts and
/// outputs counted where the lowering succeeds, with the blocks where code
/// needed every lane of a console wave and did not have them.
pub(super) fn emit(
    program: &native::Program,
    prepared: &Prepared,
    signatures: &ConsoleSignatures,
    (options, modes, key): (&Options, LowerModes, u64),
) -> Emitted {
    let switches = options.switches;
    let early = EarlyDepth::of_program(
        program,
        &signatures.outputs,
        switches.early_depth && switches.quad_mask.is_none(),
    );
    let lowered = lower(&LowerInput {
        program: key,
        native: program,
        prepared,
        signatures,
        host: options.host,
        switches,
        modes,
    });
    if let Ok(output) = &lowered.outcome {
        early.count(&EARLY_DEPTH);
        MESH_TALLY.count(&output.mesh);
    }
    Emitted {
        outcome: lowered
            .outcome
            .map(|output| host_program(program, prepared, output)),
        needs: lowered.needs,
        loop_wide: false,
    }
}

/// The host program `lowered` makes of `program`, readied as `prepared`:
/// the static samplers of its sampler words, comparing where the program
/// compares, the table descriptors a root constant indexes and the list
/// words its code reads.
fn host_program(
    program: &native::Program,
    prepared: &Prepared,
    lowered: LowerOutput,
) -> HostProgram {
    let comparisons = lowered.finished.comparisons;
    let static_samplers = (0_u32..)
        .zip(&lowered.samplers)
        .map(|(slot, &words)| StaticSampler::decode(words, (comparisons >> slot) & 1 == 1))
        .collect();
    HostProgram {
        kind: kind_of(program.stage).unwrap_or(Kind::Compute),
        finished: lowered.finished,
        user_words: lowered.user_data,
        sampler_words: lowered.samplers,
        static_samplers,
        views: prepared.trace.views.clone(),
        structures: lowered.structures,
        lift: None,
        listed: lowered.listed,
        list_reads: Some(lowered.list_reads),
        record_reads: lowered.record_reads,
        image_reads: lowered.image_reads,
        effects: None,
    }
}

#[cfg(test)]
pub(crate) mod tests;
