//! Pipelines the game derives from others while it plays, with parts of
//! their fixed-function state replaced (device method 0x1b8), written down
//! so that pipelines can be built ahead of play from them too: the pack
//! holds only those they are derived from. One file per pack, only ever
//! added to; an entry cut short at its end is left out when read.
//!
//! ```text
//! entry  u32 bytes after it, 32-byte key, 32-byte key of the pipeline it
//!        is derived from, u8 parts, then each part
//! ```

use std::path::Path;
use std::time::UNIX_EPOCH;

/// Bytes of one part: its kind, then the description it replaces.
pub const PART: usize = 332;

/// The most parts a derivation holds.
pub const MOST_PARTS: usize = 8;

/// Bytes of an entry before its parts.
const HEAD: usize = 65;

/// A pipeline derived from another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Derivation {
    /// Its key.
    pub key: [u8; 32],
    /// The key of the pipeline it is derived from.
    pub base: [u8; 32],
    /// Its parts, [`PART`] bytes each.
    pub parts: Vec<u8>,
}

/// What names the pack of the archive at `archive` and the files kept for
/// it: the archive's size and the second of its last change, so a changed
/// archive is read again.
pub fn identity(archive: &Path) -> Option<String> {
    let meta = std::fs::metadata(archive).ok()?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_secs());
    Some(format!("{}-{modified}", meta.len()))
}

/// Appends `derivation` to `out` as an entry.
pub fn encode(derivation: &Derivation, out: &mut Vec<u8>) {
    let count = (derivation.parts.len() / PART).min(MOST_PARTS);
    let body = HEAD + count * PART;
    out.extend_from_slice(&u32::try_from(body).unwrap_or(0).to_le_bytes());
    out.extend_from_slice(&derivation.key);
    out.extend_from_slice(&derivation.base);
    out.push(u8::try_from(count).unwrap_or(0));
    out.extend_from_slice(&derivation.parts[..count * PART]);
}

/// Calls `each` with every whole entry of `bytes` after its length; how
/// many there are and where the last one ends.
fn walk(bytes: &[u8], mut each: impl FnMut(&[u8])) -> (usize, usize) {
    let (mut count, mut at) = (0, 0);
    while let Some(head) = bytes.get(at..at + 4) {
        let body = usize::try_from(u32::from_le_bytes([head[0], head[1], head[2], head[3]]))
            .unwrap_or(usize::MAX);
        let Some(entry) = bytes.get(at + 4..).and_then(|rest| rest.get(..body)) else {
            break;
        };
        let parts = usize::from(entry.get(HEAD - 1).copied().unwrap_or(u8::MAX));
        if parts > MOST_PARTS || body != HEAD + parts * PART {
            break;
        }
        each(entry);
        count += 1;
        at += 4 + body;
    }
    (count, at)
}

/// Every whole entry of `bytes`, and where the last one ends.
pub fn decode(bytes: &[u8]) -> (Vec<Derivation>, usize) {
    let mut entries = Vec::new();
    let (_, end) = walk(bytes, |entry| {
        let mut key = [0; 32];
        let mut base = [0; 32];
        key.copy_from_slice(&entry[..32]);
        base.copy_from_slice(&entry[32..64]);
        entries.push(Derivation {
            key,
            base,
            parts: entry[HEAD..].to_vec(),
        });
    });
    (entries, end)
}

/// How many whole entries `bytes` holds.
pub fn count(bytes: &[u8]) -> usize {
    walk(bytes, |_| {}).0
}

#[cfg(test)]
mod tests {
    use super::{Derivation, PART, count, decode, encode};

    /// Entries read back as written, and an entry cut short at the end is
    /// left out.
    #[test]
    fn entries_round_trip() {
        let first = Derivation {
            key: [1; 32],
            base: [2; 32],
            parts: vec![7; PART * 2],
        };
        let second = Derivation {
            key: [3; 32],
            base: [1; 32],
            parts: Vec::new(),
        };
        let mut bytes = Vec::new();
        encode(&first, &mut bytes);
        encode(&second, &mut bytes);
        let whole = bytes.len();
        encode(&first, &mut bytes);
        bytes.truncate(bytes.len() - 10);
        let (entries, end) = decode(&bytes);
        assert_eq!(entries, [first, second]);
        assert_eq!(end, whole);
        assert_eq!(count(&bytes), 2);
    }
}
