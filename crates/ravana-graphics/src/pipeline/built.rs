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
//! history alone.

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

/// The keys the warm built for this run, once it built every record.
static BUILT: OnceLock<Option<HashSet<String>>> = OnceLock::new();

/// The keys `text` holds for the translator of `fingerprint`, when its
/// warm built every record; none for another translator or a warm not
/// done.
pub fn keys_of(text: &str, fingerprint: &str) -> Option<HashSet<String>> {
    let mut lines = text.lines();
    let ours = lines.next()? == fingerprint && lines.next()? == COMPLETE;
    ours.then(|| lines.map(str::to_owned).collect())
}

/// Whether the record of `key` is new since the warm built every record,
/// so it is started at its creation; never before the warm is done, for
/// another translator, or with `RAVANA_EARLY_UNBUILT=0`.
pub fn lacks(key: &str) -> bool {
    EARLY_UNBUILT.on()
        && BUILT
            .get_or_init(read)
            .as_ref()
            .is_some_and(|keys| !keys.contains(key))
}

/// The keys of this run's way of ray tracing from beside the library, for
/// this run's translator.
fn read() -> Option<HashSet<String>> {
    let folder = super::translation::cache_root()?.join(super::library::FOLDER);
    let name = if crate::structures::wanted() {
        RAYS
    } else {
        PLAIN
    };
    let text = std::fs::read_to_string(folder.join(name)).ok()?;
    let fingerprint = super::translation::translator()?.fingerprint().to_owned();
    let keys = keys_of(&text, &fingerprint);
    tracing::info!(target: "pipelines", file = name, keys = keys.as_ref().map_or(0, HashSet::len), done = keys.is_some(), "the keys the warm built are read");
    keys
}

#[cfg(test)]
mod tests {
    use super::{COMPLETE, keys_of};

    /// The keys are taken only from a file of this translator whose warm
    /// built every record, every line after the second a key.
    #[test]
    fn reads_the_keys_of_a_done_warm() {
        let done = format!("ab12\n{COMPLETE}\n00ff\n11ee\n");
        let keys = keys_of(&done, "ab12").unwrap();
        assert!(keys.contains("00ff") && keys.contains("11ee"));
        assert_eq!(keys.len(), 2);
        assert_eq!(keys_of(&done, "cd34"), None);
        assert_eq!(keys_of("ab12\npartial\n00ff\n", "ab12"), None);
        assert_eq!(keys_of("ab12\n", "ab12"), None);
        assert_eq!(keys_of("", "ab12"), None);
        assert!(
            keys_of(&format!("ab12\n{COMPLETE}\n"), "ab12")
                .unwrap()
                .is_empty()
        );
    }
}
