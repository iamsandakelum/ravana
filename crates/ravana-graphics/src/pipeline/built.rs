//! The keys of the pipelines the warm built, which it writes beside the
//! pipeline library for each way of ray tracing, [`PLAIN`] without host
//! structures and [`RAYS`] with them: the translator's fingerprint on the
//! first line, [`COMPLETE`] on the second once every record of the book of
//! created pipelines is built, refused or built by another book, then a
//! key a line. Once the warm built them all under this run's translator, a
//! record whose key it did not build is new since, and is started at its
//! creation as early, the queue's lowest list: the library holds the rest.
//! Before that the play history alone starts records early, as most of the
//! book would be new. `RAVANA_EARLY_UNBUILT=0` leaves creation to the play
//! history alone. The keys of a warm not done tell the hold's line too why
//! a pipeline it made was missing from the library (`super::missed`).

use std::collections::HashSet;
use std::sync::OnceLock;

use ravana_core::switches::{Flag, Rule};

/// Starts records the warm did not build at their creation: unless `0`.
static EARLY_UNBUILT: Flag = Flag::new("RAVANA_EARLY_UNBUILT", Rule::OnUnlessZero);

/// The file of the keys built without host structures.
pub const PLAIN: &str = "built-keys.txt";

/// The file of the keys built with host structures.
pub const RAYS: &str = "built-keys-rays.txt";

/// The second line of a file whose warm built every record.
pub const COMPLETE: &str = "complete";

/// What the warm built for this run's translator, read once.
static BUILT: OnceLock<Option<Warmed>> = OnceLock::new();

/// What the warm built for a translator: the keys of the records of the
/// book of created pipelines it built, refused or found built by another
/// book, and whether that was every record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warmed {
    /// Whether every record of the book was so.
    pub complete: bool,
    /// The keys of those that were.
    pub keys: HashSet<String>,
}

/// What `text` says the warm built for the translator of `fingerprint`,
/// done or not; none for another translator or a file that does not read.
pub fn warmed_of(text: &str, fingerprint: &str) -> Option<Warmed> {
    let mut lines = text.lines();
    (lines.next()? == fingerprint).then_some(())?;
    let complete = lines.next()? == COMPLETE;
    Some(Warmed {
        complete,
        keys: lines.map(str::to_owned).collect(),
    })
}

/// Whether the record of `key` is new since the warm built every record,
/// so it is started at its creation; never before the warm is done, for
/// another translator, or with `RAVANA_EARLY_UNBUILT=0`.
pub fn lacks(key: &str) -> bool {
    EARLY_UNBUILT.on()
        && warmed().is_some_and(|warmed| warmed.complete && !warmed.keys.contains(key))
}

/// What the warm built for this run's translator and way of ray tracing,
/// read from beside the library the first time; none without such a file.
pub fn warmed() -> Option<&'static Warmed> {
    BUILT.get_or_init(read).as_ref()
}

/// What the warm built for this run's way of ray tracing, from beside the
/// library, for this run's translator.
fn read() -> Option<Warmed> {
    let folder = super::translation::cache_root()?.join(super::library::FOLDER);
    let name = if crate::structures::wanted() {
        RAYS
    } else {
        PLAIN
    };
    let text = std::fs::read_to_string(folder.join(name)).ok()?;
    let fingerprint = super::translation::translator()?.fingerprint().to_owned();
    let warmed = warmed_of(&text, &fingerprint);
    tracing::info!(target: "pipelines", file = name, keys = warmed.as_ref().map_or(0, |warmed| warmed.keys.len()), done = warmed.as_ref().is_some_and(|warmed| warmed.complete), "the keys the warm built are read");
    warmed
}

#[cfg(test)]
mod tests {
    use super::{COMPLETE, warmed_of};

    /// The keys are taken from a file of this translator, every line after
    /// the second a key, done when its second line says the warm built
    /// every record; another translator's or a file cut short gives none.
    #[test]
    fn reads_the_keys_of_a_warm() {
        let done = warmed_of(&format!("ab12\n{COMPLETE}\n00ff\n11ee\n"), "ab12").unwrap();
        assert!(done.complete);
        assert!(done.keys.contains("00ff") && done.keys.contains("11ee"));
        assert_eq!(done.keys.len(), 2);
        assert_eq!(
            warmed_of(&format!("ab12\n{COMPLETE}\n00ff\n"), "cd34"),
            None
        );
        let partial = warmed_of("ab12\npartial\n00ff\n", "ab12").unwrap();
        assert!(!partial.complete);
        assert!(partial.keys.contains("00ff"));
        assert_eq!(warmed_of("ab12\n", "ab12"), None);
        assert_eq!(warmed_of("", "ab12"), None);
        let empty = warmed_of(&format!("ab12\n{COMPLETE}\n"), "ab12").unwrap();
        assert!(empty.complete && empty.keys.is_empty());
    }
}
