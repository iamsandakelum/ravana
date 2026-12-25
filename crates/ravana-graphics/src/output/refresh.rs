//! A diagnostic, `RAVANA_REFRESH_TRIGGER=<file>`: each time the file
//! appears, looked for every 15 frames, what its words name is renewed from
//! the title's own state at once, said, and the file removed. `feed` sends
//! the whole fed heap up again from title memory; `answers` moves the
//! memory table's answers over all memory, so every view, table and range
//! kept on them is found again at its next use; `slots` takes every
//! mirrored slot as made from no record, so each is made again from its
//! record at its next readying; `all` does the three. A picture fault a
//! stale copy keeps alive stops at the word that renews that copy.

use ravana_core::switches::Text;

/// The file whose appearing asks for a renewal: `RAVANA_REFRESH_TRIGGER`.
static TRIGGER: Text = Text::new("RAVANA_REFRESH_TRIGGER");

/// The frames between two looks for the file.
const EVERY: u64 = 15;

/// Looks for the file at frame `number`, every [`EVERY`] frames, and
/// renews what its words name, each said; the file is removed first, so
/// one appearing asks once.
pub fn presented(number: u64) {
    if !number.is_multiple_of(EVERY) {
        return;
    }
    let Some(file) = TRIGGER.get() else {
        return;
    };
    let Ok(text) = std::fs::read_to_string(file) else {
        return;
    };
    if std::fs::remove_file(file).is_err() {
        return;
    }
    for word in words(&text) {
        renew(word, number);
    }
}

/// The words of `text`, split at commas and white space, empty ones left
/// out.
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|letter: char| letter == ',' || letter.is_whitespace())
        .filter(|word| !word.is_empty())
}

/// Renews what `word` names at frame `number`, said; a word naming
/// nothing is said as left.
fn renew(word: &str, number: u64) {
    match word {
        "feed" => crate::memory::feed::written_whole(),
        "answers" => crate::memory::table::answers_moved(),
        "slots" => crate::descriptor::pc::forget_all_built(),
        "all" => {
            crate::memory::feed::written_whole();
            crate::memory::table::answers_moved();
            crate::descriptor::pc::forget_all_built();
        }
        _ => {
            tracing::warn!(target: "host", word, "a word of the refresh trigger names nothing; left (RAVANA_REFRESH_TRIGGER)");
            return;
        }
    }
    tracing::info!(target: "host", word, frame = number, "renewed from the title's own state (RAVANA_REFRESH_TRIGGER)");
}

#[cfg(test)]
mod tests {
    use super::words;

    /// Words split at commas and white space, empty ones left out.
    #[test]
    fn words_split_at_commas_and_spaces() {
        let found: Vec<&str> = words("feed, slots\nanswers  all,,").collect();
        assert_eq!(found, ["feed", "slots", "answers", "all"]);
    }
}
