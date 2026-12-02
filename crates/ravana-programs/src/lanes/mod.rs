//! The program form seen from one lane: which instructions a lane runs,
//! which way it leaves each block and what holds on entering it, as
//! functions in a store of binary decision diagrams over facts of the
//! lanes.

pub mod bdd;
pub mod form;
#[cfg(test)]
mod tests;
