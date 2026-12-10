//! The pipelines play asks for on any PC, shipped with Ravana. The warm
//! before play builds those of the game's pipeline pack on a first start
//! and those of the book of created pipelines once play has recorded the
//! book; the runtime starts each one as the game creates it, so a first
//! start's render phases hold for them as a played home's phases hold for
//! its own play history.

/// The pipelines play asks for on any PC, by key in hex, a line each: of
/// the game's pipeline pack and of the book of created pipelines, those a
/// new game's first minutes and its prologue ask for, and those play on
/// the saves Ravana is tried on went on to ask for.
pub const FIRST_PIPELINES: &str = include_str!("first-pipelines.txt");

/// The keys [`FIRST_PIPELINES`] names, blank lines left out.
pub fn first_keys() -> impl Iterator<Item = &'static str> {
    FIRST_PIPELINES
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::first_keys;

    /// Every key is 32 lowercase hex digits and none is named twice.
    #[test]
    fn keys_are_whole_and_named_once() {
        let mut seen = HashSet::new();
        for key in first_keys() {
            assert_eq!(key.len(), 32, "{key}");
            assert!(
                key.bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)),
                "{key}"
            );
            assert!(seen.insert(key), "{key} named twice");
        }
        assert!(seen.len() > 2_000);
    }
}
