//! Changes the runtime writes over a mapped title image before any of its
//! code runs, worked out here from bytes alone: the frame-rate change
//! ([`rate`]) and the write sites that look before they write ([`sites`]).
//! Making the image writable and writing them is the runtime's part.

pub mod rate;
pub mod sites;

#[cfg(test)]
mod tests;
