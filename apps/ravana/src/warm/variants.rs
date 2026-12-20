//! The quad-mask variants earlier play asked for, given to the book of
//! created pipelines so the warm builds them. The runtime makes a
//! pipeline's quad-mask variant, for the draws the console limits to some
//! pixels of each quad, as a record of its own under a key of its own, and
//! starts those its play history names as the game creates their
//! pipelines, so the render phases' hold waits for them. The book holds
//! only the pipelines the game creates, so no warm built a variant, and the
//! driver built each one again while the game loaded once a change of the
//! translator or the driver, or the library made again, had left it out of
//! the library. Before a warm reads the book, each record whose variant's
//! key earlier play asked for, by the runtime's early list or the
//! pipelines shipped with Ravana, and which the book does not hold yet,
//! gains an entry of its stages and state under the variant's key, which
//! the runtime reads back as the variant: it is then named, built and kept
//! in the library as any record. Never while the game plays, as the game
//! appends to the book then. `RAVANA_WARM_QUAD_MASK=0` adds none, those
//! added before staying in the book, as does `RAVANA_QUAD_MASK=0`, with
//! which the game makes no variant.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::Path;

use ravana_core::switches::{Flag, Rule};

/// Gives the book the quad-mask variants earlier play asked for unless
/// `0`.
static QUAD_MASK: Flag = Flag::new("RAVANA_WARM_QUAD_MASK", Rule::OnUnlessZero);

/// The runtime's own switch for the variants, which the game takes from
/// Ravana's environment: with `0` it draws whole and makes none.
static DRAWN: Flag = Flag::new("RAVANA_QUAD_MASK", Rule::OnUnlessZero);

/// What follows a record's key in the hash of its variant's key, as the
/// runtime keys it.
const VARIANT: &[u8] = b"quad-mask variant";

/// The bytes of a record's key.
const KEY: usize = 16;

/// The bytes of the length before each record of the pipelines file.
const LENGTH: usize = 4;

/// The key the runtime gives the quad-mask variant of the record whose key
/// is `key`: the first 16 bytes of the BLAKE3 hash of the key and
/// [`VARIANT`].
fn key_of(key: &[u8; KEY]) -> [u8; KEY] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(key);
    hasher.update(VARIANT);
    let mut variant = [0; KEY];
    variant.copy_from_slice(&hasher.finalize().as_bytes()[..KEY]);
    variant
}

/// `bytes` in lowercase hex.
fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

/// The whole records of the book's pipelines file `bytes`, each after its
/// length, in order, up to a torn last one; and where the last ends.
fn records(bytes: &[u8]) -> (Vec<&[u8]>, usize) {
    let mut found = Vec::new();
    let mut at = 0_usize;
    while let Some(head) = bytes.get(at..at + LENGTH) {
        let length = usize::try_from(u32::from_le_bytes([head[0], head[1], head[2], head[3]]))
            .unwrap_or(usize::MAX);
        let Some(record) = (at + LENGTH)
            .checked_add(length)
            .and_then(|end| bytes.get(at + LENGTH..end))
        else {
            break;
        };
        found.push(record);
        at += LENGTH + length;
    }
    (found, at)
}

/// What the book's pipelines file `bytes` gains: for each whole record
/// whose variant's key, in hex, `asked` holds and the file does not, the
/// record with that key in place of its own, its length before it, once
/// each, in the book's order; with how many, and where the file's last
/// whole record ends.
fn gained(bytes: &[u8], asked: &HashSet<String>) -> (Vec<u8>, usize, usize) {
    let (found, end) = records(bytes);
    let key = |record: &[u8]| -> Option<[u8; KEY]> { record.get(..KEY)?.try_into().ok() };
    let held: HashSet<[u8; KEY]> = found.iter().filter_map(|&record| key(record)).collect();
    let mut added = HashSet::new();
    let mut more = Vec::new();
    for &record in &found {
        let Some(variant) = key(record).map(|key| key_of(&key)) else {
            continue;
        };
        if held.contains(&variant) || !asked.contains(&hex(&variant)) || !added.insert(variant) {
            continue;
        }
        more.extend(
            u32::try_from(record.len())
                .unwrap_or(u32::MAX)
                .to_le_bytes(),
        );
        more.extend(variant);
        more.extend(&record[KEY..]);
    }
    (more, added.len(), end)
}

/// Gives the book's pipelines file at `path` the quad-mask variants
/// `asked` names that it does not hold, as [`gained`] finds them, appended
/// in one write so nothing the file holds is ever cut: how many it gained;
/// none with `RAVANA_WARM_QUAD_MASK=0` or `RAVANA_QUAD_MASK=0`, no book,
/// or a torn tail, as a run ended while writing leaves until the runtime
/// cuts it at its next start.
///
/// # Errors
///
/// When the file cannot be read or written.
pub(super) fn add(path: &Path, asked: &HashSet<String>) -> std::io::Result<usize> {
    if !QUAD_MASK.on() || !DRAWN.on() {
        return Ok(0);
    }
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(error),
    };
    let (more, count, end) = gained(&bytes, asked);
    if count == 0 || end != bytes.len() {
        return Ok(0);
    }
    OpenOptions::new()
        .append(true)
        .open(path)?
        .write_all(&more)?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{KEY, add, gained, hex, key_of, records};

    /// A record of the pipelines file: its length, its `key`, then `rest`.
    fn record(key: [u8; KEY], rest: &[u8]) -> Vec<u8> {
        let mut bytes = u32::try_from(KEY + rest.len())
            .unwrap()
            .to_le_bytes()
            .to_vec();
        bytes.extend(key);
        bytes.extend(rest);
        bytes
    }

    /// A variant's key is the first 16 bytes of the BLAKE3 hash of its
    /// record's key and `quad-mask variant`, as the runtime's test of the
    /// key it gives a variant pins it too.
    #[test]
    fn variant_keys_are_the_runtimes() {
        let ramp: [u8; KEY] = std::array::from_fn(|at| u8::try_from(at).unwrap());
        assert_eq!(hex(&key_of(&[0; KEY])), "e7a1c3fd7ef9239532a528fcec77d8f2");
        assert_eq!(hex(&key_of(&ramp)), "7b456af49142f3bb983b87a602d3a5b4");
    }

    /// The book gains the variant of each record earlier play asked for,
    /// after its records in their order, of the record's stages and state
    /// under the variant's key, once each: not a variant it holds, one no
    /// one asked for, or one of a record it does not hold; a torn tail is
    /// left out.
    #[test]
    fn gains_the_variants_play_asked_for() {
        let first = record([1; KEY], b"stages and state one");
        let second = record([2; KEY], b"stages and state two");
        let held = record(key_of(&[2; KEY]), b"stages and state two");
        let twin = record([1; KEY], b"stages and state one");
        let mut book = [first.clone(), second, held, twin].concat();
        let whole = book.len();
        book.extend([40, 0, 0, 0, 7]);
        let asked: HashSet<String> = [[1; KEY], [2; KEY], [3; KEY]]
            .iter()
            .map(|key| hex(&key_of(key)))
            .chain([hex(&[1; KEY])])
            .collect();
        let (more, count, end) = gained(&book, &asked);
        assert_eq!((count, end), (1, whole));
        assert_eq!(more, record(key_of(&[1; KEY]), b"stages and state one"));
        let (found, _) = records(&more);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0][KEY..], first[4 + KEY..]);
        assert_eq!(gained(&book, &HashSet::new()).1, 0);
    }

    /// The file gains them at its end, and a warm after finds nothing more
    /// to add; a book that is not there, or one with a torn tail, which the
    /// runtime cuts first, gains none and is left as it is.
    #[test]
    fn adds_them_to_the_book() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("known-pipelines.bin");
        assert_eq!(add(&path, &HashSet::new()).unwrap(), 0);
        let first = record([5; KEY], b"a graphics record");
        let torn = [first.clone(), vec![9, 0]].concat();
        std::fs::write(&path, &torn).unwrap();
        let asked: HashSet<String> = [hex(&key_of(&[5; KEY]))].into();
        assert_eq!(add(&path, &asked).unwrap(), 0);
        assert_eq!(std::fs::read(&path).unwrap(), torn);
        std::fs::write(&path, &first).unwrap();
        assert_eq!(add(&path, &asked).unwrap(), 1);
        let written = std::fs::read(&path).unwrap();
        let (found, end) = records(&written);
        assert_eq!((found.len(), end), (2, written.len()));
        assert_eq!(found[0], &first[4..]);
        assert_eq!(found[1][..KEY], key_of(&[5; KEY]));
        assert_eq!(found[1][KEY..], first[4 + KEY..]);
        assert_eq!(add(&path, &asked).unwrap(), 0);
        assert_eq!(std::fs::read(&path).unwrap(), written);
    }
}
