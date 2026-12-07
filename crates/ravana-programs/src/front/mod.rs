//! The front of the translation: a native program's machine code turned
//! into the program form the lowering works on. The code is decoded and
//! cut into blocks, scalars the console's compiler saved in VGPR lanes are
//! taken back to scalar moves, loops entered at more than one block are
//! split, and every register dword is renamed into values written once.
//! A compute program's user-table loads can then be replaced by the
//! parameters they load, and the form rebuilt without early-outs or skips.

mod build;
pub mod forms;
pub(crate) mod graph;
pub mod ir;
mod loops;
pub mod marks;
mod park;
pub(crate) mod rebuild;
mod ssa;
#[cfg(test)]
mod tests;
pub mod user_table;

pub use build::build;

/// Why the front end could not take a program.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FrontError {
    /// The machine code contradicts itself.
    #[error("invalid code at byte {offset:#x}: {reason}")]
    Isa {
        /// Where.
        offset: u32,
        /// Why, one text for each kind.
        reason: &'static str,
    },
    /// The translation does not take what the program does.
    #[error("refused at byte {offset:#x}: {what}")]
    Refusal {
        /// Where.
        offset: u32,
        /// What.
        what: &'static str,
    },
}
