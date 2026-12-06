//! The game's render phases marked on the threads that record them, with
//! `RAVANA_PHASE_TIMES=1` (`ravana_graphics::phase`): code put in the place
//! of the game's invoke, which runs a pushed phase's record function with
//! its object and argument, marks its thread as recording the record's
//! phase for the length of the call. With `RAVANA_SKIP_PHASES` naming
//! phase numbers, for measured comparisons only, those phases record only
//! their begin and end, as the game's own empty phases do, so what they
//! would draw keeps what the frame before left.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use ravana_core::switches::Text;
use ravana_graphics::phase;
use ravana_sys::patch::{self, detour};
use ravana_title::hooks::{Passes, RECORD_NUMBER, RECORD_OBJECT};

/// `RAVANA_SKIP_PHASES`: phase numbers, comma-separated, recorded empty.
static SKIP_PHASES: Text = Text::new("RAVANA_SKIP_PHASES");

/// The invoke as it was.
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// The image's base and the build's table, set before the invoke is taken
/// over.
static TABLE: OnceLock<(usize, Passes)> = OnceLock::new();

/// A record function's first call, `begin(object, number, 1)`.
type Begin = extern "system" fn(u64, u64, u64) -> u64;

/// A record function's last, `end()`.
type End = extern "system" fn() -> u64;

/// The invoke, given the record and three registers more.
type Invoke = extern "system" fn(u64, u64, u64, u64) -> u64;

/// The phases `text` names, a bit each below `phase::PHASES`: whole
/// numbers apart by commas; others ignored.
fn skipped(text: &str) -> [u64; 2] {
    let mut bits = [0_u64; 2];
    for number in text
        .split(',')
        .filter_map(|part| part.trim().parse::<usize>().ok())
    {
        if number < phase::PHASES {
            bits[number / 64] |= 1 << (number % 64);
        }
    }
    bits
}

/// Whether phase `number` is among the bits `bits` names.
fn among(bits: [u64; 2], number: u16) -> bool {
    let number = usize::from(number);
    number < phase::PHASES && bits[number / 64] & (1 << (number % 64)) != 0
}

/// Whether phase `number` is recorded empty, as `RAVANA_SKIP_PHASES` says.
fn skips(number: u16) -> bool {
    static SKIPPED: OnceLock<[u64; 2]> = OnceLock::new();
    among(
        *SKIPPED.get_or_init(|| SKIP_PHASES.get().map_or([0; 2], skipped)),
        number,
    )
}

/// The `N` bytes at `address`, read through the guarded copy; `None` at no
/// address or when they cannot be read.
fn bytes<const N: usize>(address: usize) -> Option<[u8; N]> {
    let mut out = [0_u8; N];
    (address != 0 && ravana_sys::safe::read(address, &mut out)).then_some(out)
}

/// The phase the record at `record` names; [`phase::NONE`] when it cannot
/// be read or is out of range.
fn number_of(record: usize) -> u16 {
    if record == 0 {
        return phase::NONE;
    }
    record
        .checked_add(RECORD_NUMBER)
        .and_then(bytes::<4>)
        .and_then(|word| u16::try_from(u32::from_le_bytes(word)).ok())
        .unwrap_or(phase::NONE)
}

/// Records phase `number` of the record at `record` empty, its begin and
/// end alone, as the game's own empty phases do, giving what the end
/// gives; none when its object cannot be read or the table is not set.
fn record_empty(record: usize, number: u16) -> Option<u64> {
    if record == 0 {
        return None;
    }
    let (base, table) = TABLE.get()?;
    let object = u64::from_le_bytes(bytes::<8>(record.checked_add(RECORD_OBJECT)?)?);
    let begin = unsafe { std::mem::transmute::<usize, Begin>(base + table.begin) };
    let end = unsafe { std::mem::transmute::<usize, End>(base + table.end) };
    begin(object, u64::from(number), 1);
    Some(end())
}

/// In place of the invoke: the record's phase marked on this thread while
/// its function runs, or the phase recorded empty when skipped; timed for
/// the game's split with `RAVANA_GAME_SPLIT=1` (`crate::split`).
extern "system" fn invoke(record: u64, rdx: u64, r8: u64, r9: u64) -> u64 {
    let at = usize::try_from(record).unwrap_or(0);
    let number = number_of(at);
    let before = phase::enter(number);
    let entered = crate::split::phase_entered(number);
    let skipped = if skips(number) {
        record_empty(at, number)
    } else {
        None
    };
    let result = skipped.unwrap_or_else(|| {
        let original =
            unsafe { std::mem::transmute::<usize, Invoke>(ORIGINAL.load(Ordering::Acquire)) };
        original(record, rdx, r8, r9)
    });
    crate::split::phase_left(entered);
    phase::leave(before);
    result
}

/// Puts code in the place of the game's invoke, in the image at `base`
/// whose executable hashes to `build`, with `RAVANA_PHASE_TIMES=1`, phases
/// to skip named or `RAVANA_GAME_SPLIT=1`, its start checked first, and
/// starts the game's split with that switch. Called before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    crate::split::start(base);
    if !phase::on() && SKIP_PHASES.get().is_none() && !crate::split::on() {
        return;
    }
    let Some(passes) = build
        .and_then(ravana_title::hooks::hooks)
        .map(|hooks| hooks.passes)
    else {
        tracing::info!(target: "host", "this build is unknown to Ravana; its render phases are not told apart (RAVANA_PHASE_TIMES)");
        return;
    };
    let site = passes.invoke;
    if !patch::holds(base + site.offset, site.start) {
        tracing::warn!(target: "host", offset = format_args!("{:#x}", site.offset), "the game's phase invoke differs from the known build's; its render phases are not told apart");
        return;
    }
    let _ = TABLE.set((base, passes));
    let hook = invoke as *const () as usize;
    match unsafe { detour::detour(base + site.offset, site.start, site.moved, hook, &ORIGINAL) } {
        Ok(()) => {
            tracing::info!(target: "host", skipped = SKIP_PHASES.get().unwrap_or(""), "the game's render phases are told apart on the threads that record them (RAVANA_PHASE_TIMES, RAVANA_SKIP_PHASES)");
        }
        Err(error) => {
            tracing::warn!(target: "host", %error, "the game's phase invoke could not be taken over; its render phases are not told apart");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{among, skipped};

    /// Phase numbers are read from a comma list, spaces allowed, others
    /// and those out of range ignored, each its own bit.
    #[test]
    fn skipped_phases_are_read_from_a_list() {
        let bits = skipped(" 36, 21,x, 999,127,0");
        for number in [0, 21, 36, 127] {
            assert!(among(bits, number));
        }
        for number in [1, 20, 22, 64, 126, 128, u16::MAX] {
            assert!(!among(bits, number));
        }
        assert_eq!(skipped(""), [0, 0]);
    }
}
