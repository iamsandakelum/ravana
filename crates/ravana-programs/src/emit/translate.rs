//! Translating a console container: the native program its `DXIL` part
//! holds, else its `ACCC` part, the first of a stage the translation
//! takes, readied by the front end and emitted once with the container's
//! signatures. A program that comes out needing waves of 64 lanes on a
//! host whose waves have 32 is refused.

use crate::ShaderError;
use crate::container::{Container, Tag};
use crate::dxil::container::Kind;
use crate::emit::EmitError;
use crate::emit::binding::UserWord;
use crate::emit::console_signature::{self, ConsoleSignatures};
use crate::emit::early_depth::{EARLY_DEPTH, EarlyDepth};
use crate::emit::program::Finished;
use crate::emit::samplers::StaticSampler;
use crate::front::FrontError;
use crate::lower::options::{HostFacts, LowerSwitches};
use crate::lower::{LowerInput, Refusal, lower_program};
use crate::native::{self, Stage};
use crate::prepare::{Prepared, prepare};
use crate::trace::View;

/// Why a container whose program part holds no program of a stage the
/// translation takes is refused.
pub const NO_STAGE: &str = "a container without a vertex, pixel, compute or mesh program";

/// Why a program that needs waves of 64 lanes on a host whose waves have
/// 32 is refused.
pub const NO_WAVE32: &str = "no wave32 lowering for this wave64 program";

/// Why a container with neither a `DXIL` nor an `ACCC` part is malformed.
const NO_PART: &str = "no DXIL part";

/// The lanes of a console wave run as two host waves.
const WIDE: u32 = 64;

/// The lanes of the host waves that run a console wave of 64 as two.
const NARROW: u32 = 32;

/// What a translation is told besides the container: the host it is for
/// and the switches in force, each read once by the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Options {
    /// The host the program is translated for.
    pub host: HostFacts,
    /// The lowering's switches.
    pub switches: LowerSwitches,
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
    let container = Container::parse(data)?;
    let part = container
        .part(Tag::DXIL)
        .or_else(|| container.part(Tag::ACCC))
        .ok_or(ShaderError::Malformed(NO_PART))?;
    let programs = native::programs(part)?;
    let program = programs
        .iter()
        .find(|program| kind_of(program.stage).is_some())
        .ok_or(Refusal {
            offset: 0,
            reason: NO_STAGE,
        })?;
    let prepared = prepare(program)?;
    let signatures = signatures_of(&container, program.stage)?;
    emitted(program, &prepared, &signatures, options).map_err(Into::into)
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

/// The emissions of `program`, readied as `prepared`, with `signatures`:
/// one, refused where it needs waves of 64 lanes on a host whose waves
/// have 32.
///
/// # Errors
///
/// Returns the lowering's refusal, or [`NO_WAVE32`] at byte 0.
fn emitted(
    program: &native::Program,
    prepared: &Prepared,
    signatures: &ConsoleSignatures,
    options: &Options,
) -> Result<HostProgram, Refusal> {
    let made = emit(program, prepared, signatures, options)?;
    if made.finished.wave_size == Some(WIDE) && options.host.widest_wave == NARROW {
        return Err(Refusal {
            offset: 0,
            reason: NO_WAVE32,
        });
    }
    Ok(made)
}

/// One emission of `program`, readied as `prepared`, with `signatures`: the
/// early test a pixel program is given decided, the lowering, the decision
/// counted once the lowering succeeds, and the static samplers of its
/// sampler words, comparing where the program compares.
///
/// # Errors
///
/// Returns the lowering's refusal.
fn emit(
    program: &native::Program,
    prepared: &Prepared,
    signatures: &ConsoleSignatures,
    options: &Options,
) -> Result<HostProgram, Refusal> {
    let early = EarlyDepth::of_program(program, &signatures.outputs, options.switches.early_depth);
    let lowered = lower_program(&LowerInput {
        native: program,
        prepared,
        signatures,
        host: options.host,
        switches: options.switches,
    })?;
    early.count(&EARLY_DEPTH);
    let comparisons = lowered.finished.comparisons;
    let static_samplers = (0_u32..)
        .zip(&lowered.samplers)
        .map(|(slot, &words)| StaticSampler::decode(words, (comparisons >> slot) & 1 == 1))
        .collect();
    Ok(HostProgram {
        kind: kind_of(program.stage).unwrap_or(Kind::Compute),
        finished: lowered.finished,
        user_words: lowered.user_data,
        sampler_words: lowered.samplers,
        static_samplers,
        views: prepared.trace.views.clone(),
    })
}

#[cfg(test)]
mod tests;
