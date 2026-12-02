//! Emission: the binding contract a translated program keeps with the
//! host, and the builder that makes a program's DXIL and container.

pub mod binding;
pub mod program;

#[cfg(test)]
mod tests;
