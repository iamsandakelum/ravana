//! A diagnostic, `RAVANA_REFRESH_TRIGGER=<file>`: each time the file
//! appears, looked for every 15 frames, what its words name is done at
//! once, said, and the file removed. `feed` sends the whole fed heap up
//! again from title memory; `answers` moves the memory table's answers
//! over all memory, so every view, table and range kept on them is found
//! again at its next use; `slots` takes every mirrored slot as made from no
//! record, so each is made again from its record at its next readying;
//! `all` does the three. A picture fault a stale copy keeps alive stops at
//! the word that renews that copy.
//!
//! Four more words make a part of the work safe until their `-off` word
//! or `safe-off`, so a fault of timing stops at the word that orders its
//! part: `serial` waits for the card to finish each submission of the
//! game's before the next is sent; `barriers` records a full barrier ahead
//! of every draw, dispatch and indirect execution of the game's; `fills`
//! copies every constant view at its sending rather than binding it where
//! it lies; `feeds` sends the whole fed heap up again at every submission
//! of the game's, so a fault of a stale copy that the game rewrites each
//! frame stops while it is on, where `feed` renews it only once.
//!
//! Two words turn the frame capture's parts on mid-run, so a fault that a
//! run started with them never shows can be caught once it shows:
//! `targets` keeps the textures and the order of calls of the frames a
//! burst keeps, as `RAVANA_CAPTURE_TARGETS`, and `constants` the bytes of
//! every constant view those frames bind, as `RAVANA_CAPTURE_CONSTANTS=all`,
//! until `targets-off` and `constants-off`.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use ravana_core::switches::Text;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_FENCE_FLAG_NONE, ID3D12CommandQueue, ID3D12Device, ID3D12Fence,
};

/// The file whose appearing asks for a renewal: `RAVANA_REFRESH_TRIGGER`.
static TRIGGER: Text = Text::new("RAVANA_REFRESH_TRIGGER");

/// The frames between two looks for the file.
const EVERY: u64 = 15;

/// Whether each submission of the game's is waited for: `serial`.
static SERIAL: AtomicBool = AtomicBool::new(false);

/// Whether a full barrier goes ahead of every call of the game's:
/// `barriers`.
static BARRIERS: AtomicBool = AtomicBool::new(false);

/// Whether constant views are copied at their sending: `fills`.
static FILLS: AtomicBool = AtomicBool::new(false);

/// Whether the whole fed heap goes up again at every submission of the
/// game's: `feeds`.
static FEEDS: AtomicBool = AtomicBool::new(false);

/// Whether kept frames keep their textures and order of calls: `targets`.
static TARGETS: AtomicBool = AtomicBool::new(false);

/// Whether kept frames keep every constant view's bytes: `constants`.
static CONSTANTS: AtomicBool = AtomicBool::new(false);

/// The fence [`finish`] signals and waits on, made at its first use; none
/// where the device makes none.
static FENCE: OnceLock<Option<ID3D12Fence>> = OnceLock::new();

/// The last value [`finish`] signalled.
static SIGNALLED: AtomicU64 = AtomicU64::new(0);

/// Looks for the file at frame `number`, every [`EVERY`] frames, and does
/// what its words name, each said; the file is removed first, so one
/// appearing asks once.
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

/// Whether each submission of the game's is waited for.
pub fn serial() -> bool {
    SERIAL.load(Ordering::Relaxed)
}

/// Whether a full barrier goes ahead of every call of the game's.
pub fn barriers() -> bool {
    BARRIERS.load(Ordering::Relaxed)
}

/// Whether constant views are copied at their sending.
pub fn fills() -> bool {
    FILLS.load(Ordering::Relaxed)
}

/// Whether the whole fed heap goes up again at every submission of the
/// game's.
pub fn feeds() -> bool {
    FEEDS.load(Ordering::Relaxed)
}

/// Sends the whole fed heap up again from title memory when `feeds` is
/// on, as the game submits.
pub fn submitted() {
    if feeds() {
        crate::memory::feed::written_whole();
    }
}

/// Whether kept frames keep their textures and order of calls.
pub fn targets() -> bool {
    TARGETS.load(Ordering::Relaxed)
}

/// Whether kept frames keep every constant view's bytes.
pub fn constants() -> bool {
    CONSTANTS.load(Ordering::Relaxed)
}

/// Signals a fence of its own on `queue` of `device` and waits until the
/// card passes it, everything put on the queue before then run.
pub fn finish(device: &ID3D12Device, queue: &ID3D12CommandQueue) {
    let Some(fence) = FENCE
        .get_or_init(|| unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.ok())
        .as_ref()
    else {
        return;
    };
    let value = SIGNALLED.fetch_add(1, Ordering::AcqRel) + 1;
    if unsafe { queue.Signal(fence, value) }.is_err() {
        return;
    }
    if unsafe { fence.GetCompletedValue() } < value {
        let _ = unsafe { fence.SetEventOnCompletion(value, HANDLE::default()) };
    }
}

/// The words of `text`, split at commas and white space, empty ones left
/// out.
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|letter: char| letter == ',' || letter.is_whitespace())
        .filter(|word| !word.is_empty())
}

/// The switch `word` sets and the value it sets, for the words that make
/// a part safe or let it go and those that turn a part of the capture on
/// or off.
fn safety(word: &str) -> Option<(&'static AtomicBool, bool)> {
    match word {
        "serial" => Some((&SERIAL, true)),
        "serial-off" => Some((&SERIAL, false)),
        "barriers" => Some((&BARRIERS, true)),
        "barriers-off" => Some((&BARRIERS, false)),
        "fills" => Some((&FILLS, true)),
        "fills-off" => Some((&FILLS, false)),
        "feeds" => Some((&FEEDS, true)),
        "feeds-off" => Some((&FEEDS, false)),
        "targets" => Some((&TARGETS, true)),
        "targets-off" => Some((&TARGETS, false)),
        "constants" => Some((&CONSTANTS, true)),
        "constants-off" => Some((&CONSTANTS, false)),
        _ => None,
    }
}

/// Does what `word` names at frame `number`, said; a word naming nothing
/// is said as left.
fn renew(word: &str, number: u64) {
    if let Some((switch, on)) = safety(word) {
        switch.store(on, Ordering::Relaxed);
        tracing::info!(target: "host", word, frame = number, serial = serial(), barriers = barriers(), fills = fills(), feeds = feeds(), targets = targets(), constants = constants(), "a part made safe or let go, or the capture's part turned on or off (RAVANA_REFRESH_TRIGGER)");
        return;
    }
    match word {
        "feed" => crate::memory::feed::written_whole(),
        "answers" => crate::memory::table::answers_moved(),
        "slots" => crate::descriptor::pc::forget_all_built(),
        "all" => {
            crate::memory::feed::written_whole();
            crate::memory::table::answers_moved();
            crate::descriptor::pc::forget_all_built();
        }
        "safe-off" => {
            for switch in [&SERIAL, &BARRIERS, &FILLS, &FEEDS] {
                switch.store(false, Ordering::Relaxed);
            }
            tracing::info!(target: "host", word, frame = number, "every part made safe let go (RAVANA_REFRESH_TRIGGER)");
            return;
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
    use super::{safety, words};

    /// Words split at commas and white space, empty ones left out.
    #[test]
    fn words_split_at_commas_and_spaces() {
        let found: Vec<&str> = words("feed, slots\nanswers  all,,").collect();
        assert_eq!(found, ["feed", "slots", "answers", "all"]);
    }

    /// Each safe part and each part of the capture has a word that sets it
    /// and one that lets it go.
    #[test]
    fn safe_parts_have_words_both_ways() {
        for word in [
            "serial",
            "barriers",
            "fills",
            "feeds",
            "targets",
            "constants",
        ] {
            assert_eq!(safety(word).map(|(_, on)| on), Some(true));
            let off = format!("{word}-off");
            assert_eq!(safety(&off).map(|(_, on)| on), Some(false));
        }
        assert!(safety("feed").is_none());
    }
}
