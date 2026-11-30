//! The room gate new PC textures pass. What Ravana holds of the card's
//! memory, with a texture's bytes and the room kept for render targets,
//! stays under a line below the budget Windows grants; new memory keeps the
//! card's use 256 MiB under the budget itself and leaves the PC 1.5 GiB of
//! commit, as the card's memory is charged to the process's commit one to
//! one; textures are admitted no faster than 64 MiB a tenth of a second,
//! those that grow no faster than 32 MiB beside them, nor while their fills
//! already queued weigh 256 MiB. Windows makes memory resident past the
//! budget on this card when asked, so the line has to be held here. Past
//! the line, small textures of a texture's smallest levels are still
//! admitted while what Ravana holds stays under 97 hundredths of the
//! budget, so the views of new textures show them rather than nothing.

use std::sync::atomic::{AtomicU64, Ordering};

/// A mebibyte.
const MIB: u64 = 1 << 20;

/// Bytes of the card's budget new memory leaves free.
const CARD_SPARE: u64 = 256 * MIB;

/// Bytes of commit new memory leaves free.
const COMMIT_SPARE: u64 = 1536 * MIB;

/// The least bytes new memory is weighed as: a block's.
const LEAST: u64 = 64 * MIB;

/// Bytes admitted per window of [`WINDOW_MS`]: for first showings,
/// returns and work, and for textures that grow.
const ALLOWANCE: [u64; 2] = [64 * MIB, 32 * MIB];

/// The share of the budget, in hundredths, small textures made for want of
/// room fill what Ravana holds up to: past the budget, the system moves the
/// card's memory into the PC's.
const SMALL_PERCENT: u64 = 97;

/// The length of an allowance's window.
const WINDOW_MS: u64 = 100;

/// Bytes of fills queued in the background past which nothing more is
/// admitted.
const BACKLOG: u64 = 256 * MIB;

/// Room kept for render targets while they hold still.
const RESERVE: u64 = 256 * MIB;

/// The most room kept for render targets while they grow.
const MOST_RESERVE: u64 = 1536 * MIB;

/// Growth of the render targets over the last 20 seconds that counts as
/// growing.
const GROWING: u64 = 64 * MIB;

/// Room a texture that holds more levels than before leaves to first
/// showings.
const GROWTH_HEADROOM: u64 = 256 * MIB;

/// The most bytes of filled textures always admitted on the first showing,
/// whatever the line says: no more than an eighth of the budget.
const FLOOR: u64 = 512 * MIB;

/// Who asks for room.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ask {
    /// A texture no view showed yet.
    FirstShow,
    /// A texture coming back after it was let go.
    Return,
    /// A texture that needs more levels than it holds.
    Growth,
    /// Work that reads or writes the texture directly, which cannot wait.
    Forced,
}

/// Where new bytes come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Block {
    /// Room free in a block already resident.
    Fits,
    /// A new block.
    New,
    /// A committed texture of its own.
    Committed,
}

/// Why room was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// What Ravana holds would pass the line.
    Line,
    /// The card's use would come within 256 MiB of its budget.
    Real,
    /// The PC would have less than 1.5 GiB of commit left.
    Commit,
    /// This tenth of a second's allowance is spent.
    Paced,
    /// Fills queued already weigh too much.
    Backlog,
}

impl Refusal {
    /// Its place in [`REFUSED`].
    const fn index(self) -> usize {
        self as usize
    }
}

/// Refusals by [`Refusal`], and forced admissions, since the start.
static REFUSED: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

/// The window of each allowance being spent, in tenths of a second from
/// the start plus 1.
static WINDOW: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Bytes admitted in each [`WINDOW`].
static SPENT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The line, in percent of the budget, that `RAVANA_VRAM_LINE_PERCENT`
/// sets (50 to 97); `None` when it sets none.
fn line_percent() -> Option<u64> {
    static PERCENT: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *PERCENT.get_or_init(|| {
        std::env::var("RAVANA_VRAM_LINE_PERCENT")
            .ok()
            .and_then(|value| value.trim().parse::<u64>().ok())
            .map(|percent| percent.clamp(50, 97))
    })
}

/// The line held textures stay under with a budget of `budget` bytes:
/// [`crate::budget::line`], or `RAVANA_VRAM_LINE_PERCENT` of the budget.
pub(crate) fn line(budget: u64) -> u64 {
    line_percent().map_or_else(
        || crate::budget::line(budget),
        |percent| budget / 100 * percent,
    )
}

/// The room kept for render targets: [`RESERVE`], or twice what they grew
/// by over the last 20 seconds while they grow, up to [`MOST_RESERVE`].
pub(crate) fn reserve(grew: u64) -> u64 {
    if grew >= GROWING {
        (2 * grew).clamp(RESERVE, MOST_RESERVE)
    } else {
        RESERVE
    }
}

/// The figures the gate weighs a texture against.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Figures {
    /// What Ravana holds of the card: its use, with what was made since it
    /// was asked, less what lies free in mapped blocks and the spare
    /// blocks, which new textures take before new memory.
    pub(crate) held: u64,
    /// The line.
    pub(crate) line: u64,
    /// The room kept for render targets.
    pub(crate) reserve: u64,
    /// The card's use and what was made since it was asked.
    pub(crate) used: u64,
    /// The card's budget.
    pub(crate) budget: u64,
    /// Bytes of filled textures alive.
    pub(crate) textures: u64,
    /// Commit left.
    pub(crate) commit: u64,
    /// Bytes of fills queued in the background.
    pub(crate) backlog: u64,
}

/// The figures now.
pub(crate) fn figures() -> Figures {
    let card = crate::budget::card();
    let blocks = crate::vram::held();
    let used = card.used + crate::budget::since_asked(&card);
    Figures {
        held: used.saturating_sub(blocks.free_ripe + blocks.spare * crate::vram::BLOCK),
        line: line(card.budget),
        reserve: reserve(crate::ledger::targets_grew()),
        used,
        budget: card.budget,
        textures: crate::ledger::kind(crate::ledger::Kind::Textures),
        commit: ravana_sys::memory::status().map_or(u64::MAX, |status| status.commit_available),
        backlog: crate::upload::background().1,
    }
}

/// Whether `bytes` of a texture from `block`, asked by `ask`, may be made
/// now with the card and the PC at `figures`, `now_ms` milliseconds from
/// the start: below the line with the targets' room, or under the floor for
/// a first showing; new memory within the budget and commit; within the
/// allowance and the backlog. Forced asks are always admitted.
///
/// # Errors
///
/// The first test that failed, counted.
pub(crate) fn admit(
    bytes: u64,
    block: Block,
    ask: Ask,
    figures: &Figures,
    now_ms: u64,
) -> Result<(), Refusal> {
    let allowance = usize::from(ask == Ask::Growth);
    let tested = test(bytes, block, ask, figures).and_then(|()| {
        if spend(bytes, now_ms, ask == Ask::Forced, allowance) {
            Ok(())
        } else {
            Err(Refusal::Paced)
        }
    });
    match tested {
        Ok(()) if ask == Ask::Forced => {
            REFUSED[5].fetch_add(1, Ordering::Relaxed);
        }
        Ok(()) => {}
        Err(refusal) => {
            REFUSED[refusal.index()].fetch_add(1, Ordering::Relaxed);
        }
    }
    tested
}

/// [`admit`]'s tests but the allowance, uncounted.
fn test(bytes: u64, block: Block, ask: Ask, figures: &Figures) -> Result<(), Refusal> {
    if ask == Ask::Forced {
        return Ok(());
    }
    let headroom = if ask == Ask::Growth {
        GROWTH_HEADROOM
    } else {
        0
    };
    let floor = FLOOR.min(figures.budget / 8);
    let under_floor = ask == Ask::FirstShow && figures.textures + bytes <= floor;
    let wanted = figures.held + bytes + figures.reserve;
    if figures.budget > 0 && !under_floor && wanted > figures.line.saturating_sub(headroom) {
        return Err(Refusal::Line);
    }
    if block != Block::Fits {
        let weighed = bytes.max(LEAST);
        if figures.budget > 0 && figures.used + weighed > figures.budget.saturating_sub(CARD_SPARE)
        {
            return Err(Refusal::Real);
        }
        if figures.commit < COMMIT_SPARE + bytes {
            return Err(Refusal::Commit);
        }
    }
    if figures.backlog > BACKLOG {
        return Err(Refusal::Backlog);
    }
    Ok(())
}

/// Takes `bytes` from allowance `which` of the window at `now_ms`, whether
/// or not it has them when `anyway`; whether it had.
fn spend(bytes: u64, now_ms: u64, anyway: bool, which: usize) -> bool {
    let (Some(window_of), Some(spent), Some(&allowance)) =
        (WINDOW.get(which), SPENT.get(which), ALLOWANCE.get(which))
    else {
        return anyway;
    };
    let window = now_ms / WINDOW_MS + 1;
    if window_of.swap(window, Ordering::AcqRel) != window {
        spent.store(0, Ordering::Release);
    }
    spent
        .try_update(Ordering::AcqRel, Ordering::Acquire, |spent| {
            (anyway || spent + bytes <= allowance || spent == 0).then_some(spent + bytes)
        })
        .is_ok()
}

/// Whether a small texture of `bytes` from `block`, made for want of room,
/// may be made now with the card and the PC at `figures`, `now_ms`
/// milliseconds from the start: what Ravana holds stays under
/// [`SMALL_PERCENT`] of the budget, new memory within the budget and
/// commit, within the allowance of first showings.
///
/// # Errors
///
/// The first test that failed, uncounted.
pub(crate) fn admit_small(
    bytes: u64,
    block: Block,
    figures: &Figures,
    now_ms: u64,
) -> Result<(), Refusal> {
    if figures.budget > 0 && figures.held + bytes > figures.budget / 100 * SMALL_PERCENT {
        return Err(Refusal::Line);
    }
    if block != Block::Fits {
        let weighed = bytes.max(LEAST);
        if figures.budget > 0 && figures.used + weighed > figures.budget.saturating_sub(CARD_SPARE)
        {
            return Err(Refusal::Real);
        }
        if figures.commit < COMMIT_SPARE + bytes {
            return Err(Refusal::Commit);
        }
    }
    if spend(bytes, now_ms, false, 0) {
        Ok(())
    } else {
        Err(Refusal::Paced)
    }
}

/// Whether `bytes` of new card memory fit now: under the card's budget
/// less 256 MiB, with 1.5 GiB of commit left.
pub(super) fn new_memory(bytes: u64) -> bool {
    let card = crate::budget::card();
    let weighed = bytes.max(LEAST);
    let used = card.used + crate::budget::since_asked(&card);
    let fits_card = card.budget == 0 || used + weighed <= card.budget.saturating_sub(CARD_SPARE);
    let commit = ravana_sys::memory::status().map_or(u64::MAX, |status| status.commit_available);
    fits_card && commit >= COMMIT_SPARE + bytes
}

/// Refusals so far: by the line, the card's budget, commit, the allowance
/// and the backlog, then forced admissions.
pub(crate) fn refused() -> [u64; 6] {
    REFUSED
        .each_ref()
        .map(|count| count.load(Ordering::Relaxed))
}

#[cfg(test)]
mod tests {
    use super::{Ask, Block, Figures, MIB, Refusal, admit_small, reserve, test};

    /// A card of `budget` MiB holding `held` MiB, its use the same, with
    /// plenty of commit and no backlog.
    fn card(budget: u64, held: u64) -> Figures {
        Figures {
            held: held * MIB,
            line: crate::budget::line(budget * MIB),
            reserve: 256 * MIB,
            used: held * MIB,
            budget: budget * MIB,
            textures: 1024 * MIB,
            commit: 16 << 30,
            backlog: 0,
        }
    }

    /// A texture that grows keeps 256 MiB of headroom a first showing does
    /// not.
    #[test]
    fn growth_keeps_headroom() {
        let figures = card(7123, 6410 - 256 - 200);
        assert_eq!(
            test(64 * MIB, Block::Fits, Ask::FirstShow, &figures),
            Ok(())
        );
        assert_eq!(
            test(64 * MIB, Block::Fits, Ask::Growth, &figures),
            Err(Refusal::Line)
        );
    }

    /// New memory is refused within 256 MiB of the budget, a piece of a
    /// block already made is not.
    #[test]
    fn new_blocks_refused_within_256_mib_of_budget() {
        let mut figures = card(7123, 5000);
        figures.used = (7123 - 256 - 32) * MIB;
        assert_eq!(
            test(MIB, Block::New, Ask::FirstShow, &figures),
            Err(Refusal::Real)
        );
        assert_eq!(test(MIB, Block::Fits, Ask::FirstShow, &figures), Ok(()));
    }

    /// New memory is refused with less than 1.5 GiB of commit left.
    #[test]
    fn commit_floor_refuses() {
        let mut figures = card(7123, 3000);
        figures.commit = 1536 * MIB;
        assert_eq!(
            test(MIB, Block::Committed, Ask::FirstShow, &figures),
            Err(Refusal::Commit)
        );
    }

    /// A full backlog stops admission, and forced asks pass anyway.
    #[test]
    fn backlog_stops_admission_but_not_forced() {
        let mut figures = card(7123, 9000);
        figures.backlog = 300 * MIB;
        assert_eq!(
            test(MIB, Block::Fits, Ask::Return, &figures),
            Err(Refusal::Line)
        );
        figures.held = 1000 * MIB;
        assert_eq!(
            test(MIB, Block::Fits, Ask::Return, &figures),
            Err(Refusal::Backlog)
        );
        figures.held = 9000 * MIB;
        assert_eq!(test(MIB, Block::New, Ask::Forced, &figures), Ok(()));
    }

    /// Small textures pass the line, up to 97 hundredths of the budget.
    #[test]
    fn small_textures_pass_the_line_up_to_the_budget() {
        let figures = card(7123, 6500);
        assert_eq!(
            test(MIB, Block::Fits, Ask::FirstShow, &figures),
            Err(Refusal::Line)
        );
        assert_eq!(admit_small(MIB, Block::Fits, &figures, 1_000_000), Ok(()));
        let full = card(7123, 7000);
        assert_eq!(
            admit_small(MIB, Block::Fits, &full, 2_000_000),
            Err(Refusal::Line)
        );
    }

    /// The room kept for targets grows with them, between 256 MiB and
    /// 1.5 GiB, and falls back once they hold still.
    #[test]
    fn reserve_grows_then_settles() {
        assert_eq!(reserve(0), 256 * MIB);
        assert_eq!(reserve(63 * MIB), 256 * MIB);
        assert_eq!(reserve(300 * MIB), 600 * MIB);
        assert_eq!(reserve(4000 * MIB), 1536 * MIB);
    }
}
