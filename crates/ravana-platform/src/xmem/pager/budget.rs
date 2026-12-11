//! The pool budget streamed memory gets. The game sizes its budgets by the
//! console it sees, the pool's and one for each of its ten categories, for
//! a console's memory; the card's copies of what it streams follow what it
//! streams, so a card with less memory than the GPU-optimal memory of a
//! console that keeps it apart, the Series X, has the pool's budget lowered
//! in their ratio, and the categories' in the same ratio, so the game's own
//! fit thins what it streams by category rather than having hand-outs
//! refused. A card with as much keeps the game's. A console that keeps no
//! memory apart for its GPU, the Series S, shares all of it between the
//! processor and the GPU, so no card is set against it: the game keeps its
//! own budget, as on the console, and is never refused for a budget it did
//! not set, the card's copies held under the card's budget by the band
//! choice of streamed textures. The
//! budget is set once, before the game hands anything out, and never moved
//! while the world runs: a budget stepped down under a running world has
//! the game retry the hand-outs it refuses many times a frame and shed what
//! it holds slowly. `RAVANA_STREAM_BUDGET_MB` names the pool's budget in
//! MiB instead, on either console, and `0` keeps the game's. Only ever
//! lower.

use ravana_core::switches::Number;

use super::Title;

/// `RAVANA_STREAM_BUDGET_MB`: the pool's budget in MiB, in place of the
/// game's when lower; `0` keeps the game's.
static STREAM_BUDGET_MB: Number = Number::new("RAVANA_STREAM_BUDGET_MB");

/// The game's streaming categories.
pub(super) const CATEGORIES: usize = 10;

/// What a budget is rounded down to: the game counts its use in 64 KiB
/// pages.
const PAGE_MASK: u64 = !0xFFFF;

/// Lowers the game's budgets as the switch or the card says, from the
/// pager's init: the game has set them just before and hands nothing out
/// before it. The panels are handed the game's own pool budget and the one
/// the pool keeps.
pub(super) fn lower(title: &Title) {
    let own = peek(title.budget);
    lower_from(title, own);
    ravana_graphics::output::overlay::pool_told(own, peek(title.budget));
}

/// [`lower`] for a game whose own pool budget is `own`.
fn lower_from(title: &Title, own: u64) {
    let card = card_budget();
    let card_own = card_own_memory();
    let console = gpu_memory(super::super::budget::console().title_memory());
    let asked = asked(own, STREAM_BUDGET_MB.get(), (card, console));
    let card_mib = card.map(|bytes| bytes >> 20);
    let console_mib = console.map(|bytes| bytes >> 20);
    let Some(asked) = asked else {
        tracing::info!(target: "xmem", own_mib = own >> 20, card_mib, console_mib, "streamed memory keeps the game's pool budget");
        return;
    };
    let Some(categories) = lower_to(title, asked) else {
        tracing::warn!(target: "xmem", asked_mib = asked >> 20, own_mib = own >> 20, "the pool budget asked for streamed memory is not below the game's, which stays");
        return;
    };
    let mib = |which: usize| {
        categories
            .iter()
            .map(|category| category[which] >> 20)
            .collect::<Vec<_>>()
    };
    let card_own_mib = card_own.map(|bytes| bytes >> 20);
    tracing::info!(target: "xmem", own_mib = own >> 20, lowered_mib = peek(title.budget) >> 20, card_mib, card_own_mib, console_mib, categories_mib = ?mib(0), lowered_categories_mib = ?mib(1), "the game's pool budget for streamed memory lowered, its category budgets in the same ratio");
}

/// The pool budget asked for the game's `own`: the MiB `named` by
/// `RAVANA_STREAM_BUDGET_MB`, 0 keeping the game's; else, for a card of
/// `card` bytes set against a console of `console` bytes of GPU memory,
/// their ratio ([`from_card`]); none to keep the game's.
pub(super) fn asked(
    own: u64,
    named: Option<i64>,
    (card, console): (Option<u64>, Option<u64>),
) -> Option<u64> {
    match named {
        Some(mib) => u64::try_from(mib)
            .ok()
            .map(|mib| mib.saturating_mul(1 << 20))
            .filter(|&bytes| bytes != 0),
        None => card
            .zip(console)
            .and_then(|(card, console)| from_card(own, card, console)),
    }
}

/// Lowers the game's pool budget to `asked` on 64 KiB and each category's
/// in the same ratio: each category's budget before and after, or `None`
/// when the ask is under a page or not below the game's, nothing changed.
pub(super) fn lower_to(title: &Title, asked: u64) -> Option<[[u64; 2]; CATEGORIES]> {
    let asked = asked & PAGE_MASK;
    let own = peek(title.budget);
    if asked == 0 || asked >= own {
        return None;
    }
    let mut categories = [[0; 2]; CATEGORIES];
    for (index, category) in categories.iter_mut().enumerate() {
        let at = title.categories + 8 * index;
        let old = peek(at);
        let new = scale(old, asked, own);
        poke(at, new);
        *category = [old, new];
    }
    poke(title.budget, asked);
    Some(categories)
}

/// The pool budget a card of `card` bytes gives the game's `own`, against
/// a console of `console` bytes of GPU memory: lowered in their ratio, or
/// `None` when the card has as much or more.
pub(super) fn from_card(own: u64, card: u64, console: u64) -> Option<u64> {
    (card < console).then(|| scale(own, card, console))
}

/// `bytes` in the ratio `to` to `from`, rounded down to 64 KiB.
fn scale(bytes: u64, to: u64, from: u64) -> u64 {
    let scaled = u128::from(bytes) * u128::from(to) / u128::from(from.max(1));
    u64::try_from(scaled).unwrap_or(u64::MAX) & PAGE_MASK
}

/// The GPU memory a card is set against, of a console whose game memory is
/// `title_memory`, GPU-optimal and standard bytes: its GPU-optimal memory;
/// none for a console that keeps none apart, whose memory the processor
/// and the GPU share, so that all of it overstates what the game gives the
/// GPU.
pub(super) fn gpu_memory((gpu_optimal, _): (usize, usize)) -> Option<u64> {
    (gpu_optimal > 0).then(|| u64::try_from(gpu_optimal).unwrap_or(u64::MAX))
}

/// The card's memory budget, once the card is up.
fn card_budget() -> Option<u64> {
    let host = ravana_graphics::host::host()?;
    let adapter = host.adapter()?;
    ravana_graphics::video::video_memory(adapter).map(|memory| memory.budget)
}

/// The card's memory of its own, once the card is up.
fn card_own_memory() -> Option<u64> {
    let host = ravana_graphics::host::host()?;
    ravana_graphics::video::own_memory(host.adapter()?)
}

/// Eight bytes of the game's at `at`.
fn peek(at: usize) -> u64 {
    unsafe { std::ptr::with_exposed_provenance::<u64>(at).read_volatile() }
}

/// Writes `value` over eight bytes of the game's at `at`.
fn poke(at: usize, value: u64) {
    unsafe { std::ptr::with_exposed_provenance_mut::<u64>(at).write_volatile(value) };
}
