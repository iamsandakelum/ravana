//! The files module of Ravana's import table: the console's drives over
//! host folders, the game's calls to Windows and to the C runtime that
//! take paths, rewritten through them, and its reads into memory the
//! guards watch. Nothing the game calls may change the game folder: once
//! drives are mounted, a call that could write anywhere but the folder of
//! a writable drive is refused.

pub mod calls;
pub mod crt;
pub mod drives;
pub mod reads;

#[cfg(test)]
mod tests;

/// The module's exports, by name.
pub fn exports() -> Vec<(&'static str, usize)> {
    let mut exports = calls::exports();
    exports.extend(crt::exports());
    exports.extend(reads::exports());
    exports
}
