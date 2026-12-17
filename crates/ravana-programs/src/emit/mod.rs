//! Emission: the binding contract a translated program keeps with the
//! host, the builder that makes a program's DXIL and container, the
//! console's signatures as the PC program declares them, whether a pixel
//! program is given the host's early depth test, the forms a pixel
//! program's exports take for its pipeline's targets, the static samplers of
//! the samplers a program writes into its code, the geometry stage that
//! draws rectangle lists, the switches the emitter reads, the patches of
//! named programs, the screen effects a player may leave out, the programs
//! that complete a pipeline of one translated program, the console's quad
//! sample mask as the host draws it, the translation of a whole console
//! container, the ladder of the forms a program stuck for want of every
//! lane is emitted in again, and the mesh outputs past the host's 32 KiB a
//! pipeline's pixel program never reads.

use crate::ShaderError;

pub mod binding;
pub mod console_signature;
pub mod early_depth;
pub mod exports;
pub mod feeder;
pub mod ladder;
pub mod named;
pub mod program;
pub mod quad_mask;
pub mod rectangles;
pub mod samplers;
pub mod screen_effects;
pub mod switches;
pub mod translate;
pub mod unread;

#[cfg(test)]
mod differential_tests;
#[cfg(test)]
mod tests;

/// Why a program is not emitted.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EmitError {
    /// Its console container contradicts itself.
    #[error(transparent)]
    Malformed(#[from] ShaderError),
    /// It declares what the translation does not take.
    #[error("refused: {0}")]
    Refused(&'static str),
}
