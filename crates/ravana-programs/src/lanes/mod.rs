//! The program form seen from one lane: which instructions a lane runs,
//! which way it leaves each block and what holds on entering it, as
//! functions in a store of binary decision diagrams over facts of the
//! lanes; and the regions of the branches each lane takes its own way.

pub mod bdd;
pub mod form;
pub mod regions;
#[cfg(test)]
mod tests;
