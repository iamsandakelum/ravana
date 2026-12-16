//! The caches on the card giving way before it runs out, with the texture
//! detail `larp mode`. Each cache lets its memory go once the card's use
//! passes a line of its own under the target the kept textures keep the
//! card under: the first the reserve they keep under the target, and each
//! next a quarter of the reserve nearer, so every cache has given way
//! before the use reaches the target, which lies under the budget past which
//! Windows moves memory to the PC's. In their order:
//!
//! 1. The spares, from the reserve under the target: the card's kept heaps
//!    of buffers keep no empty heap and its pools of texture blocks no empty
//!    block, the ray-tracing structures keep no spare buffer and their
//!    scratch pool only what the last few seconds needed, and the memory
//!    keeper makes no heap or block ahead until the use stands one under the
//!    line again.
//! 2. The kept whole levels, from three quarters of the reserve under it:
//!    every streamed texture no token shows is dropped, and one whose
//!    tokens go goes at once.
//! 3. The texture blocks, from half the reserve under it: the emptiest leave
//!    the card, their textures moved to the others, as past the target.
//! 4. The ray-tracing structures, from a quarter of the reserve under it,
//!    with `RAVANA_RT_AT_CALL=0` only: the bottom levels no top level named
//!    for 900 frames go until the use is back under the line. With it on
//!    no bottom level is let go for room.
//!
//! On the 8 GB laptop GPU, its budget planned at 6,611 MiB, the target is
//! 5,949 MiB and the reserve 413, so the lines stand at 5,536, 5,640, 5,743
//! and 5,846 MiB. What each cache let go is counted, and the room's sweep
//! tells it with the card's use and the lines whenever any did. With any
//! other texture detail the caches keep as before.
//!
//! The spares give way for five seconds whatever the card's use and the
//! texture detail once pressed (`press`), as Windows refused the game a
//! commit: every byte the card's memory holds counts in the process's
//! commit too.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::resource::tokens::Figures;

/// A cache on the card, in the order the caches give way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cache {
    /// The empty heaps of buffers and texture blocks kept for the next, the
    /// ray-tracing structures' spare buffer, and the scratch they keep past
    /// what the last few seconds needed.
    Spares = 0,
    /// Whole streamed levels no token shows, kept for the next time.
    Kept = 1,
    /// The room lying free in the emptiest texture blocks.
    Blocks = 2,
    /// Ray-tracing bottom levels no top level named for 900 frames, with
    /// `RAVANA_RT_AT_CALL=0`.
    Structures = 3,
}

/// The caches.
const COUNT: usize = 4;

/// The quarters of the reserve under the target the first cache gives way
/// at, each next cache one fewer.
const QUARTERS: u64 = 4;

/// Every cache, in the order they give way.
pub const CACHES: [Cache; COUNT] = [Cache::Spares, Cache::Kept, Cache::Blocks, Cache::Structures];

impl Cache {
    /// Its name in lines.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Spares => "spares",
            Self::Kept => "kept levels",
            Self::Blocks => "blocks",
            Self::Structures => "structures",
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Whether the caches give way on this test thread, in place of the
    /// texture detail; not on any other.
    pub(crate) static TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Until when the spares give way on this test thread for a press, in
    /// the room's milliseconds, in place of [`PRESSED_UNTIL`]; 0 for none.
    pub(crate) static PRESSED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How long the spares give way after a press, in milliseconds.
const PRESS_MS: u64 = 5_000;

/// Until when the spares give way for a press, in the room's milliseconds;
/// 0 before the first.
#[cfg(not(test))]
static PRESSED_UNTIL: AtomicU64 = AtomicU64::new(0);

/// Until when the spares give way for a press, in the room's milliseconds:
/// in a test as its thread has it.
fn pressed_until() -> u64 {
    #[cfg(test)]
    {
        PRESSED.get()
    }
    #[cfg(not(test))]
    {
        PRESSED_UNTIL.load(Ordering::Relaxed)
    }
}

/// Has the spares give way for the next five seconds, whatever the card's
/// use and the texture detail: Windows refused the game a commit.
pub(crate) fn press() {
    let until = crate::resource::room::now_ms().saturating_add(PRESS_MS);
    #[cfg(test)]
    PRESSED.set(PRESSED.get().max(until));
    #[cfg(not(test))]
    PRESSED_UNTIL.fetch_max(until, Ordering::Relaxed);
}

/// Whether the spares give way now for a press; the clock is read only
/// once one was made.
pub(crate) fn pressed() -> bool {
    let until = pressed_until();
    until != 0 && crate::resource::room::now_ms() < until
}

/// Whether the caches give way: with the texture detail `larp mode`, read
/// once and told then; in a test as its thread has it.
pub fn on() -> bool {
    #[cfg(test)]
    {
        TESTED.get()
    }
    #[cfg(not(test))]
    {
        static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ON.get_or_init(|| {
            let on = crate::resource::detail::setting()
                == ravana_core::graphics::TextureDetail::ByCard;
            if on {
                tracing::info!(target: "d3d12", "the caches on the card give way as its use nears the kept textures' target, for the texture detail (RAVANA_TEXTURE_DETAIL)");
            }
            on
        })
    }
}

/// The target the kept textures keep a card of `budget` bytes under and the
/// reserve they keep for the next textures, as their figures give them: the
/// budget less a sixteenth, at least 256 MiB, no higher than the line copies
/// are kept under, and a sixteenth of the budget held to 256 MiB to 1 GiB.
pub fn aims(budget: u64) -> (u64, u64) {
    let figures = Figures {
        budget,
        line: crate::resource::room::card_line(budget),
        ..Figures::default()
    };
    (figures.target(), figures.reserve())
}

/// The use past which `cache` gives way under the kept textures' target and
/// reserve, `aims`: the reserve under the target for the spares, and each
/// next cache a quarter of the reserve nearer.
pub const fn line(cache: Cache, (target, reserve): (u64, u64)) -> u64 {
    target.saturating_sub(reserve / QUARTERS * (QUARTERS - cache as u64))
}

/// [`line()`] of `cache` on a card of `budget` bytes by its [`aims`]; none
/// while the caches keep, and with no budget known.
pub fn line_on(cache: Cache, budget: u64) -> Option<u64> {
    (on() && budget > 0).then(|| line(cache, aims(budget)))
}

/// [`line_on`] of `cache` with the budget the room's last sweep read.
pub fn line_now(cache: Cache) -> Option<u64> {
    line_on(cache, crate::resource::room::budget())
}

/// Whether `cache` gives way on a card using `used` bytes of `budget`: past
/// its line while the caches give way, and the spares whatever the use
/// while they are pressed (`press`).
pub fn gives_way(cache: Cache, used: u64, budget: u64) -> bool {
    (cache == Cache::Spares && pressed()) || line_on(cache, budget).is_some_and(|line| used > line)
}

/// Whether `cache` gives way with `more` bytes on the card besides its use
/// as the room's account knows it, against the budget the room's last sweep
/// read: so whether memory made ahead of need would take the card past the
/// cache's line.
pub fn near(cache: Cache, more: u64) -> bool {
    let [(used, _), _] = crate::resource::room::accounts();
    gives_way(
        cache,
        used.saturating_add(more),
        crate::resource::room::budget(),
    )
}

/// Whether `cache` gives way now, as [`near`] says with nothing more.
pub fn now(cache: Cache) -> bool {
    near(cache, 0)
}

/// What each cache let go giving way since the last telling, by [`Cache`]:
/// the things let go and their bytes.
static GAVE: [[AtomicU64; 2]; COUNT] = [const { [const { AtomicU64::new(0) }; 2] }; COUNT];

/// Counts `count` things of `bytes` in all that `cache` let go giving way.
pub fn gave(cache: Cache, count: u64, bytes: u64) {
    if count == 0 {
        return;
    }
    let counts = &GAVE[cache as usize];
    counts[0].fetch_add(count, Ordering::Relaxed);
    counts[1].fetch_add(bytes, Ordering::Relaxed);
}

/// `gave`, the things each cache let go and their bytes in [`CACHES`]'
/// order, as the line tells it: each cache that let any go, its count and
/// its MiB.
pub fn told(gave: &[[u64; 2]; COUNT]) -> String {
    CACHES
        .iter()
        .zip(gave)
        .filter(|(_, [count, _])| *count > 0)
        .map(|(cache, [count, bytes])| format!("{} {count} ({} MiB)", cache.name(), bytes >> 20))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Tells what each cache let go giving way since the last telling, when any
/// did, with the card's use of `used` bytes of `budget`, the kept textures'
/// target, each cache's line and whether the spares are pressed; the counts
/// start again.
pub fn tell(used: u64, budget: u64) {
    let gave = GAVE.each_ref().map(|counts| {
        counts
            .each_ref()
            .map(|count| count.swap(0, Ordering::Relaxed))
    });
    if gave.iter().all(|&[count, _]| count == 0) {
        return;
    }
    if pressed() {
        tracing::info!(target: "d3d12", used_mib = used >> 20, budget_mib = budget >> 20, gave = %told(&gave), "caches on the card gave way, pressed as Windows refused the game a commit (RAVANA_COMMIT_RETRY)");
        return;
    }
    let aims = aims(budget);
    let lines_mib = CACHES.map(|cache| line(cache, aims) >> 20);
    tracing::info!(target: "d3d12", used_mib = used >> 20, target_mib = aims.0 >> 20, budget_mib = budget >> 20, lines_mib = ?lines_mib, gave = %told(&gave), "caches on the card gave way as its use neared the kept textures' target (RAVANA_TEXTURE_DETAIL)");
}

#[cfg(test)]
mod tests;
