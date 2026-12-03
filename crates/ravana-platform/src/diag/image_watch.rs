//! The image watch (`RAVANA_IMAGE_WATCH=name=offset:bytes,...`): words of
//! the main image read once a second, and a line logged whenever one
//! changed, for comparing two launches' internal counters. Offsets are
//! hexadecimal, with or without `0x`; widths are 1, 2, 4 or 8 bytes, 8 by
//! default; malformed entries are left out.

use std::sync::OnceLock;
use std::time::Duration;

use ravana_core::switches::Text;

/// The words to watch.
static WATCH: Text = Text::new("RAVANA_IMAGE_WATCH");

/// Whether the watch thread was started.
static STARTED: OnceLock<()> = OnceLock::new();

/// One watched word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Word {
    /// Its name in the log.
    pub name: String,
    /// Its offset in the main image.
    pub offset: usize,
    /// Its width in bytes.
    pub width: usize,
}

/// The words `text` names.
pub fn parse(text: &str) -> Vec<Word> {
    text.split(',')
        .filter_map(|entry| {
            let (name, place) = entry.split_once('=')?;
            let (offset, width) = match place.split_once(':') {
                Some((offset, width)) => (offset, width.trim().parse().ok()?),
                None => (place, 8),
            };
            let offset = offset.trim();
            let digits = offset
                .strip_prefix("0x")
                .or_else(|| offset.strip_prefix("0X"))
                .unwrap_or(offset);
            let offset = usize::from_str_radix(digits, 16).ok()?;
            matches!(width, 1 | 2 | 4 | 8).then(|| Word {
                name: name.trim().to_owned(),
                offset,
                width,
            })
        })
        .collect()
}

/// The little-endian word of `width` bytes at `address`, read through the
/// kernel so an address that cannot be read is told, not a crash.
pub fn read_word(address: usize, width: usize) -> Option<u64> {
    let mut bytes = [0_u8; 8];
    let read = ravana_sys::vm::read_own(address, &mut bytes[..width.min(8)]);
    (read == width).then(|| u64::from_le_bytes(bytes))
}

/// Starts the watch over the main image at `base`, once, when it names
/// any word.
pub fn start(base: usize) {
    let words = WATCH.get().map_or_else(Vec::new, parse);
    if words.is_empty() || base == 0 || STARTED.set(()).is_err() {
        return;
    }
    let _ = std::thread::Builder::new()
        .name(String::from("ravana-image-watch"))
        .spawn(move || watch(base, &words));
}

/// Reads every word once a second and logs a line when any changed.
fn watch(base: usize, words: &[Word]) {
    let mut last: Vec<Option<u64>> = Vec::new();
    loop {
        let now: Vec<Option<u64>> = words
            .iter()
            .map(|word| read_word(base + word.offset, word.width))
            .collect();
        if now != last {
            let line: Vec<String> = words
                .iter()
                .zip(&now)
                .map(|(word, value)| match value {
                    Some(value) => format!("{}={value:#x}", word.name),
                    None => format!("{}=?", word.name),
                })
                .collect();
            tracing::info!(target: "image-watch", "{}", line.join(" "));
            last = now;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

#[cfg(test)]
mod tests {
    use super::{Word, parse, read_word};

    /// Case 8.2.4: the switch's entries, malformed ones left out; words read
    /// little-endian at their width, an unreadable address unknown.
    #[test]
    fn watched_words() {
        let words = parse("used=98d26d8:8, failed = 0x10:1,odd=3:3,none");
        assert_eq!(
            words,
            vec![
                Word {
                    name: String::from("used"),
                    offset: 0x98D_26D8,
                    width: 8,
                },
                Word {
                    name: String::from("failed"),
                    offset: 0x10,
                    width: 1,
                },
            ]
        );
        let bytes = [0x11_u8, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88];
        let at = bytes.as_ptr().addr();
        assert_eq!(read_word(at, 4), Some(0x4433_2211));
        assert_eq!(read_word(at + 2, 1), Some(0x33));
        assert_eq!(read_word(0x10, 8), None);
    }
}
