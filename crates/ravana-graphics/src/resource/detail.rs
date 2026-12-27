//! The texture detail: how many levels below the game's own choice every
//! streamed texture is asked for. The game picks a streamed texture's band
//! of levels, one level a band and 3 its finest, from its distance against
//! thresholds four times apart; the runtime puts a band choice of its own
//! in the place of the game's, which takes these levels off the game's
//! answer, at least band 0, and the game drops and loads the levels
//! through its own jobs and sets its own views, as it does when a texture
//! moves away or comes near: with the card levels, those jobs drop the
//! levels on the card and read them again from the files to grow them
//! back. Textures loaded whole keep every level.
//!
//! `RAVANA_TEXTURE_DETAIL`, as the settings' Textures row sets it: at
//! `on-demand` a drop must earn its keep. One level is taken off while the
//! card's use stands over the target the kept textures keep it under, and
//! what it freed is the fall of the use in its first [`SETTLE_MS`], or
//! with `RAVANA_TEXTURE_DETAIL_EMPTIED` (on unless 0) the rise of the free
//! space inside the blocks textures are cut from where that is more: the
//! levels a drop lets go leave holes in blocks the card keeps until the
//! blocks leave it, and a scene still loading raises the use meanwhile. A
//! drop that freed less than [`EARNS`] is given back as that ends and its
//! level is barred, so a second level follows only a first that freed
//! memory, while the use stands past halfway from the target to the
//! budget, before it reaches the budget, and only with
//! `RAVANA_TEXTURE_DETAIL_MOST=2` or from the use passing the budget, where
//! Windows pages the card's memory and a frame can stand until the card is
//! reset, until it stands under the target again: otherwise one level is
//! the most. A barred level is taken again
//! [`BARRED_MS`] on at the earliest, while the use stands past halfway from
//! the target to the budget and [`RISE`] above where it stood as the level
//! was barred: a level that freed too little as a scene loaded may free
//! enough in a fuller one, and a use that stands still never tries it
//! again, so the detail does not swing back and forth. With
//! `RAVANA_TEXTURE_DETAIL_STEPS` (on unless 0) a first level taken while
//! the use stands under halfway from the target to the budget comes a
//! quarter at a time, [`STEP_MS`] apart while the use stays over the
//! target: the runtime's band choice scales a texture's squared distance by
//! the square root of two for each quarter, so the textures farthest within
//! their band go first and none past the whole level, and a part earns its
//! share of [`EARNS`]; past halfway the whole level comes at once, and a
//! second level follows only a whole first. A drop that freed
//! memory is given back once it held [`HOLD_MS`] and the use, with what it
//! freed, fits under the target with room to spare; until then the blocks
//! it emptied leave the card as the pool's sweep moves their textures to
//! the others, so the use falls under the target. Each drop, the end of its
//! measure and each give-back is told with what the drop freed, the fall of
//! what the card holds outside the free space of the blocks, and what it
//! emptied inside them. `auto`, the default, is `all` on a card with 12 GB
//! of memory of its own or more and `on-demand` below it; `all` leaves the
//! game its own band choice. The choice `larp mode` asks every streamed
//! texture the card's levels below the game's choice from the start, two
//! on a card of 6 GB or less, one under 12 GB and none from 12 GB, as other
//! builds reduce texture quality, and takes none on demand.
//!
//! The band choice in the game's place ([`band`]) takes a level off as the
//! game's rule for four times the squared distance, as the thresholds stand
//! four times apart, never coarser than the band the rule gives less the
//! levels, at least band 0: every texture goes a band coarser but those
//! within half the finest band's distance, which keep their finest level,
//! so what the camera stands close to, a board read in a close look, stays
//! sharp while the levels of all the rest go. A part of a level taken off
//! scales the squared distance by the square root of two for each quarter
//! of it, so the textures farthest within their band go a level coarser
//! first, never coarser than the whole level would make them.

use std::f32::consts::SQRT_2;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use ravana_core::graphics::{DetailRuns, TextureDetail};
use ravana_core::switches::{Flag, Rule, Text};

use super::tokens::Figures;
use crate::host::Host;

/// `RAVANA_TEXTURE_DETAIL`: `auto`, the default, `all`, `on-demand` or
/// `larp mode`.
static DETAIL: Text = Text::new("RAVANA_TEXTURE_DETAIL");

/// Whether a drop is judged by what it emptied inside the blocks textures
/// are cut from as well as by the fall of the card's use:
/// `RAVANA_TEXTURE_DETAIL_EMPTIED`, on unless 0.
static EMPTIED: Flag = Flag::new("RAVANA_TEXTURE_DETAIL_EMPTIED", Rule::OnUnlessZero);

/// Whether a first level taken under halfway from the target to the budget
/// comes a quarter at a time: `RAVANA_TEXTURE_DETAIL_STEPS`, on unless 0.
static STEPS: Flag = Flag::new("RAVANA_TEXTURE_DETAIL_STEPS", Rule::OnUnlessZero);

/// `RAVANA_TEXTURE_DETAIL_MOST`: the most levels the drops on demand take
/// off, 1 or 2.
static MOST: Text = Text::new("RAVANA_TEXTURE_DETAIL_MOST");

/// The most levels the drops on demand take off unless
/// `RAVANA_TEXTURE_DETAIL_MOST` says 2: one, as other builds take on a card
/// of 8 GB. Two left every streamed texture a quarter of its sharpness
/// near and far for whole sessions on a full 8 GB card.
pub const MOST_ON_DEMAND: u32 = 1;

/// The most levels the drops on demand take off, as
/// `RAVANA_TEXTURE_DETAIL_MOST` says, [`MOST_ON_DEMAND`] when it says
/// nothing taken.
fn most_on_demand() -> u32 {
    MOST.get()
        .and_then(|text| text.trim().parse::<u32>().ok())
        .filter(|most| (1..=MOST_BELOW).contains(most))
        .unwrap_or(MOST_ON_DEMAND)
}

/// Whether the card's use passed its budget, past which Windows pages the
/// card's memory and a frame can stand for seconds until the card is
/// reset, since it last stood under the target: a second level may then be
/// taken off whatever `RAVANA_TEXTURE_DETAIL_MOST` says.
static PAST_BUDGET: AtomicBool = AtomicBool::new(false);

/// The most levels the drops on demand may take off at `seen`: as
/// `RAVANA_TEXTURE_DETAIL_MOST` says, or [`MOST_BELOW`] from the use
/// passing the budget until it stands under the target again, each change
/// told.
fn most_at(seen: Look) -> u32 {
    let past = PAST_BUDGET.load(Ordering::Relaxed);
    let now = if seen.used > seen.budget {
        true
    } else if seen.target > 0 && seen.used < seen.target {
        false
    } else {
        past
    };
    if now != past {
        PAST_BUDGET.store(now, Ordering::Relaxed);
        if now {
            tracing::warn!(target: "d3d12", used_mib = seen.used >> 20, budget_mib = seen.budget >> 20, "the card's use passed its budget: a second level of streamed textures may go until it stands under the target");
        } else {
            tracing::info!(target: "d3d12", used_mib = seen.used >> 20, target_mib = seen.target >> 20, "the card's use stands under its target again: one level at most goes, as before");
        }
    }
    if now { MOST_BELOW } else { most_on_demand() }
}

/// The most levels taken off: the bands are four and the coarsest stays.
pub const MOST_BELOW: u32 = 2;

/// The finest band.
pub const FINEST: u32 = 3;

/// The factor a whole level scales the squared distance by: four, as the
/// thresholds stand four times apart.
const LEVEL_SCALE: f32 = 4.0;

/// The factor a part of a level scales the squared distance by, by its
/// quarters: a whole level is four times the squared distance, as the
/// thresholds stand four times apart, and a quarter its fourth root.
const PART_SCALES: [f32; 4] = [1.0, SQRT_2, 2.0, 2.0 * SQRT_2];

/// How long a drop that freed memory holds before it is given back, in
/// milliseconds.
pub const HOLD_MS: u64 = 20_000;

/// How long a level barred for freeing too little stays barred at the
/// least, in milliseconds.
pub const BARRED_MS: u64 = 60_000;

/// How far the use must stand above where it stood as a level was barred
/// before that level is taken again.
pub const RISE: u64 = 128 << 20;

/// How long a drop is measured: the window after it in which the fall of
/// the use is what it freed, and before which no second level follows.
pub const SETTLE_MS: u64 = 10_000;

/// The room under the target a drop given back must leave, with what it
/// freed.
pub const MARGIN: u64 = 256 << 20;

/// The least a drop must free to be kept: the use moves by a hundred MiB
/// and more between two looks anyway.
pub const EARNS: u64 = 256 << 20;

/// The quarters a level is taken in with quarter steps.
pub const QUARTERS: u32 = 4;

/// How long a quarter of a level holds before the next is taken while the
/// use stands over the target, in milliseconds: time for the game's jobs to
/// drop the levels it asked away and for the use to show it.
pub const STEP_MS: u64 = 3_000;

/// Levels taken off now, a part of one counted whole.
static BELOW: AtomicU32 = AtomicU32::new(0);

/// Quarters of a level taken off now, four for each whole level.
static QUARTERS_BELOW: AtomicU32 = AtomicU32::new(0);

/// Whether the band choice is the runtime's.
static PLACED: AtomicBool = AtomicBool::new(false);

/// The levels taken off from the start for the run, none on demand: the
/// card's by its memory with `larp mode`.
static FIXED: AtomicU32 = AtomicU32::new(0);

/// The card's memory of its own, once read; 0 before.
static OWN: AtomicU64 = AtomicU64::new(0);

/// Where the on-demand drops stand.
static STATE: Mutex<Drops> = Mutex::new(Drops::new());

/// The on-demand drops: the levels taken off and the most that may be,
/// the quarters taken of the deepest and when the last was taken, when the
/// levels last changed, whether the last drop's measure has ended, the
/// card's use and what it holds outside the blocks' free space as the last
/// drop began, the least of each seen while it was measured, and by the
/// levels each drop took off, the fall of the use it made and the fall of
/// what the card holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Drops {
    /// The levels taken off.
    pub below: u32,
    /// The quarters of the deepest level taken off, [`QUARTERS`] for all of
    /// it; none with no level taken off.
    pub quarters: u32,
    /// When the last quarter was taken, in milliseconds.
    pub stepped: u64,
    /// The most levels that may be taken off: one less than a drop that
    /// freed under [`EARNS`] took.
    pub most: u32,
    /// The most levels that may ever be taken off, a barred level taken
    /// again included.
    pub cap: u32,
    /// When the last level barred was barred, in milliseconds, and the use
    /// then; none for no level barred.
    pub barred: (u64, u64),
    /// When the levels last changed, in milliseconds.
    pub since: u64,
    /// Whether the last drop's measure has ended, or no drop is measured.
    pub settled: bool,
    /// The use and what the card holds as the last drop began.
    pub began: (u64, u64),
    /// The least use and the least held seen while it was measured.
    pub least: (u64, u64),
    /// The fall of the use each drop made, by the levels it took off.
    pub freed: [u64; 3],
    /// The fall of what the card holds outside the blocks' free space each
    /// drop made, by the levels it took off.
    pub emptied: [u64; 3],
    /// The free space inside the blocks as the last drop began, and the
    /// most seen while it was measured.
    pub free: (u64, u64),
    /// The rise of the free space inside the blocks each drop made, by the
    /// levels it took off.
    pub opened: [u64; 3],
}

/// One look at the card: its use, the bytes lying free in the blocks
/// textures are cut from, the target the kept textures keep it under, its
/// budget, and when, in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Look {
    /// The bytes in use.
    pub used: u64,
    /// The bytes lying free in the blocks textures are cut from.
    pub free: u64,
    /// The target; 0 for none known.
    pub target: u64,
    /// The budget.
    pub budget: u64,
    /// When.
    pub now: u64,
}

impl Look {
    /// The use past which a second level is taken: halfway from the target
    /// to the budget, so the second drop comes before the use reaches the
    /// budget, not after.
    #[must_use]
    pub const fn second_line(&self) -> u64 {
        self.target
            .saturating_add(self.budget.saturating_sub(self.target) / 2)
    }

    /// What the card holds outside the free space of the blocks textures
    /// are cut from.
    #[must_use]
    pub const fn held(&self) -> u64 {
        self.used.saturating_sub(self.free)
    }
}

/// What a look did to the drops.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// Nothing that is told.
    Same,
    /// A level taken off.
    Dropped,
    /// The last drop's measure ended, the drop kept for what it freed.
    Measured,
    /// A level given back: the use has room for what its drop freed.
    Back,
    /// A level given back as its measure ended: its drop freed under
    /// [`EARNS`], and it is barred.
    Futile,
    /// A barred level taken again: [`BARRED_MS`] on, the use stands past
    /// [`Look::second_line`] and [`RISE`] above where it stood as the level
    /// was barred.
    Retried,
    /// A further quarter of a level taken off, or the rest of it at once
    /// past [`Look::second_line`].
    Stepped,
}

impl Drops {
    /// No drop.
    pub const fn new() -> Self {
        Self {
            below: 0,
            quarters: 0,
            stepped: 0,
            most: MOST_BELOW,
            cap: MOST_BELOW,
            barred: (0, 0),
            since: 0,
            settled: true,
            began: (0, 0),
            least: (0, 0),
            freed: [0; 3],
            emptied: [0; 3],
            free: (0, 0),
            opened: [0; 3],
        }
    }

    /// What the drop of `below` levels earned: the fall of the use it made,
    /// or with `by_blocks` the rise of the free space inside the blocks it
    /// made where that is more.
    #[must_use]
    pub const fn earned(&self, below: u32, by_blocks: bool) -> u64 {
        let level = slot(below);
        if by_blocks && self.opened[level] > self.freed[level] {
            self.opened[level]
        } else {
            self.freed[level]
        }
    }

    /// The drops after `look` taking each level whole, as with
    /// `RAVANA_TEXTURE_DETAIL_STEPS=0`: [`Drops::after_steps`] without
    /// quarters.
    #[must_use]
    pub const fn after(self, look: Look, by_blocks: bool) -> (Self, Change) {
        self.after_steps(look, by_blocks, false)
    }

    /// The drops after `look`, and what changed. While a drop is measured,
    /// the first [`SETTLE_MS`] after it, its fall is the use and what the
    /// card holds as it began less the least of each seen since, and the
    /// rise of the free space inside the blocks the most seen since less
    /// that as it began. At the first look past that the measure ends: a
    /// drop that earned less than [`Drops::earns`] ([`Drops::earned`], with
    /// `by_blocks` counting the blocks' free space) is given back and its
    /// level barred, and one that earned more is kept. One level more is
    /// taken while the use stands over the target with none taken off, or
    /// past [`Look::second_line`] with a whole one off whose measure ended at
    /// an earlier look having earned [`EARNS`], up to the most not barred; a
    /// barred level is taken again as [`Drops::retries`] says. With
    /// `in_quarters`, a first level taken under [`Look::second_line`] comes a
    /// quarter at a time: one more each [`STEP_MS`] while the use stands
    /// over the target, the rest at once past [`Look::second_line`], each
    /// beginning the level's measure again with what its parts freed before
    /// ([`Drops::to_quarters`]); else each level comes whole. One less once
    /// the last held [`HOLD_MS`] and
    /// the use, with what that drop earned, fits [`MARGIN`] under the
    /// target. No target known changes nothing.
    #[must_use]
    pub const fn after_steps(
        self,
        look: Look,
        by_blocks: bool,
        in_quarters: bool,
    ) -> (Self, Change) {
        if look.target == 0 {
            return (self, Change::Same);
        }
        let held = look.held();
        let elapsed = look.now.saturating_sub(self.since);
        let level = slot(self.below);
        let measuring = self.below > 0 && !self.settled;
        let within = measuring && elapsed < SETTLE_MS;
        let least = if within {
            (min(self.least.0, look.used), min(self.least.1, held))
        } else {
            self.least
        };
        let free = if within {
            (self.free.0, max(self.free.1, look.free))
        } else {
            self.free
        };
        let mut freed = self.freed;
        let mut emptied = self.emptied;
        let mut opened = self.opened;
        if within {
            freed[level] = self.began.0.saturating_sub(least.0);
            emptied[level] = self.began.1.saturating_sub(least.1);
            opened[level] = free.1.saturating_sub(free.0);
        }
        let measured = Self {
            freed,
            emptied,
            opened,
            ..self
        };
        let ends = measuring && !within;
        if ends && measured.earned(self.below, by_blocks) < self.earns() {
            let below = self.below - 1;
            let given = Self {
                barred: (look.now, look.used),
                ..measured.moved((below, below), whole(below), look, false)
            };
            return (given, Change::Futile);
        }
        let settled = self.settled || ends;
        let urgent = look.used > look.second_line();
        let deeper = (self.below == 0 && look.used > look.target)
            || (self.below == 1
                && self.quarters == QUARTERS
                && self.settled
                && urgent
                && measured.earned(1, by_blocks) >= EARNS);
        let retried = self.retries(look);
        let most = if retried { self.most + 1 } else { self.most };
        if deeper && self.below < most {
            let change = if retried {
                Change::Retried
            } else {
                Change::Dropped
            };
            let first = if in_quarters && self.below == 0 && !urgent {
                1
            } else {
                QUARTERS
            };
            return (
                measured.moved((self.below + 1, most), first, look, true),
                change,
            );
        }
        let fits = look
            .used
            .saturating_add(measured.earned(self.below, by_blocks))
            .saturating_add(MARGIN)
            <= look.target;
        if self.below > 0 && settled && elapsed >= HOLD_MS && fits {
            let below = self.below - 1;
            let given = measured.moved((below, self.most), whole(below), look, false);
            return (given, Change::Back);
        }
        let due = look.used > look.target && look.now >= self.stepped.saturating_add(STEP_MS);
        let kept = Self {
            settled,
            least,
            free,
            ..measured
        };
        if self.below > 0 && self.quarters < QUARTERS && !ends && (urgent || due) {
            let taken = if urgent { QUARTERS } else { self.quarters + 1 };
            return (kept.to_quarters(taken, look), Change::Stepped);
        }
        (kept, if ends { Change::Measured } else { Change::Same })
    }

    /// These drops held to at most `cap` levels taken off, ever.
    #[must_use]
    pub const fn capped(self, cap: u32) -> Self {
        Self {
            cap,
            most: if self.most > cap { cap } else { self.most },
            ..self
        }
    }

    /// These drops with `quarters` of their deepest level taken off at
    /// `look`: the level's measure begins again there, carrying what its
    /// parts before freed, emptied and opened, so the level is judged
    /// [`SETTLE_MS`] after its last quarter on all of them together.
    #[must_use]
    pub const fn to_quarters(self, quarters: u32, look: Look) -> Self {
        let level = slot(self.below);
        let held = look.held();
        Self {
            quarters,
            stepped: look.now,
            since: look.now,
            settled: false,
            began: (
                look.used.saturating_add(self.freed[level]),
                held.saturating_add(self.emptied[level]),
            ),
            least: (look.used, held),
            free: (look.free.saturating_sub(self.opened[level]), look.free),
            ..self
        }
    }

    /// What the drop of its deepest level must earn to be kept: [`EARNS`]
    /// for the whole level, its share for the quarters of it taken off.
    #[must_use]
    pub const fn earns(&self) -> u64 {
        match self.quarters {
            1 => EARNS / 4,
            2 => EARNS / 2,
            3 => EARNS / 4 * 3,
            _ => EARNS,
        }
    }

    /// The quarters of a level taken off in all: [`QUARTERS`] for each
    /// whole level and those taken of the deepest.
    #[must_use]
    pub const fn quarters_below(&self) -> u32 {
        if self.below == 0 {
            0
        } else {
            (self.below - 1) * QUARTERS + self.quarters
        }
    }

    /// Whether the level barred next below the levels taken off is taken
    /// again at `look`: [`BARRED_MS`] after it was barred at the earliest,
    /// no drop being measured, while the use stands past
    /// [`Look::second_line`] and [`RISE`] above where it stood as the level
    /// was barred. A level that freed too little as a scene loaded may free
    /// enough in a fuller one, and a use that stands still never tries it
    /// again.
    #[must_use]
    pub const fn retries(&self, look: Look) -> bool {
        self.below == self.most
            && self.most < self.cap
            && self.settled
            && look.now >= self.barred.0.saturating_add(BARRED_MS)
            && look.used > look.second_line()
            && look.used >= self.barred.1.saturating_add(RISE)
    }

    /// These drops moved at `look` to `levels`, the levels taken off and
    /// the most that may be, `quarters` of the deepest taken off, a fresh
    /// measure beginning there, ended at once unless `measured`.
    const fn moved(self, levels: (u32, u32), quarters: u32, look: Look, measured: bool) -> Self {
        let held = look.held();
        Self {
            below: levels.0,
            most: levels.1,
            quarters,
            stepped: look.now,
            since: look.now,
            settled: !measured,
            began: (look.used, held),
            least: (look.used, held),
            free: (look.free, look.free),
            ..self
        }
    }
}

impl Default for Drops {
    /// No drop.
    fn default() -> Self {
        Self::new()
    }
}

/// The smaller of `a` and `b`.
const fn min(a: u64, b: u64) -> u64 {
    if a < b { a } else { b }
}

/// The larger of `a` and `b`.
const fn max(a: u64, b: u64) -> u64 {
    if a > b { a } else { b }
}

/// The quarters of the deepest of `below` levels taken off, each whole:
/// none with none taken off.
const fn whole(below: u32) -> u32 {
    if below == 0 { 0 } else { QUARTERS }
}

/// The place of a drop of `below` levels among the bytes drops freed.
const fn slot(below: u32) -> usize {
    match below {
        0 => 0,
        1 => 1,
        _ => 2,
    }
}

/// The setting `RAVANA_TEXTURE_DETAIL` names: `auto`, the default, when it
/// is unset or names no setting.
pub fn setting() -> TextureDetail {
    DETAIL
        .get()
        .and_then(|text| text.parse().ok())
        .unwrap_or_default()
}

/// Whether levels come on demand with `setting` on a card of `own` bytes
/// of memory of its own, 0 for not known yet: never with `all` or `larp
/// mode`, always with `on-demand`, and with `auto` on a known card under
/// 12 GiB.
pub const fn on_demand(setting: TextureDetail, own: u64) -> bool {
    setting.runs(own).on_demand
}

/// The band of a streamed texture at squared distance `d2` against the
/// game's `thresholds`, scaled by `scale`, `quarters` quarters of a level
/// coarser: the game's rule with its whole levels off as [`whole_band`]
/// takes them; with a part of a level besides, the rule for the squared
/// distance scaled by the square root of two for each quarter of the part,
/// no coarser than the rule with one level more off.
pub fn band(d2: f32, thresholds: &[f32], scale: f32, quarters: u32) -> u32 {
    let levels = quarters / QUARTERS;
    let plain = whole_band(d2, thresholds, scale, levels);
    let part = usize::try_from(quarters % QUARTERS).unwrap_or(0);
    if part == 0 {
        return plain;
    }
    let factor = PART_SCALES.get(part).copied().unwrap_or(1.0);
    let next = whole_band(d2, thresholds, scale, levels + 1);
    whole_band(d2 * factor, thresholds, scale, levels).max(next)
}

/// The band of a streamed texture at squared distance `d2` against the
/// game's `thresholds`, scaled by `scale`, `below` levels coarser: the
/// game's rule for the squared distance four times larger for each level,
/// as the thresholds stand four times apart, never coarser than the rule's
/// band less `below`, at least 0. A texture within half the finest band's
/// distance for each level keeps the finest band; with thresholds four
/// times apart every other goes exactly `below` bands coarser.
fn whole_band(d2: f32, thresholds: &[f32], scale: f32, below: u32) -> u32 {
    let near = rule(d2 * scale, thresholds);
    if below == 0 {
        return near;
    }
    let factor = LEVEL_SCALE.powi(i32::try_from(below).unwrap_or(i32::MAX));
    rule(d2 * scale * factor, thresholds).max(near.saturating_sub(below))
}

/// The game's rule: the finest band less the `thresholds` before the first
/// over `at`, a comparison with a NaN counting as not over, at least 0.
fn rule(at: f32, thresholds: &[f32]) -> u32 {
    let first = thresholds
        .iter()
        .position(|&threshold| threshold > at)
        .unwrap_or(thresholds.len());
    FINEST.saturating_sub(u32::try_from(first).unwrap_or(u32::MAX))
}

/// Sets the levels every streamed texture is asked below the game's
/// choice from the start of the run with `setting` on a card with `card`
/// bytes of memory of its own, 0 when not known, before the band choice
/// takes the game's place: the card's levels by its memory with `larp
/// mode`, none with any other, which leaves them to the drops on demand.
/// Said when there are some; what the setting comes to there.
pub fn start(setting: TextureDetail, card: u64) -> DetailRuns {
    let runs = setting.runs(card);
    FIXED.store(runs.below, Ordering::Relaxed);
    BELOW.store(runs.below, Ordering::Relaxed);
    QUARTERS_BELOW.store(runs.below * QUARTERS, Ordering::Relaxed);
    if runs.below > 0 {
        tracing::info!(target: "d3d12", %setting, below = runs.below, card_mib = card >> 20, "streamed textures are asked for levels below the game's choice by the card's memory, from the start (RAVANA_TEXTURE_DETAIL)");
    }
    runs
}

/// The levels below the game's choice every streamed texture is asked for
/// now, a part of one counted whole.
pub fn below() -> u32 {
    BELOW.load(Ordering::Relaxed)
}

/// The quarters of a level below the game's choice every streamed texture
/// is asked for now, four for each whole level; read at every band the game
/// chooses.
pub fn quarters_below() -> u32 {
    QUARTERS_BELOW.load(Ordering::Relaxed)
}

/// The game's band choice is the runtime's: the drops reach it.
pub fn placed() {
    PLACED.store(true, Ordering::Relaxed);
}

/// The card's memory of its own, from `host`'s adapter, read once.
fn own_memory(host: &Host) -> u64 {
    let known = OWN.load(Ordering::Relaxed);
    if known != 0 {
        return known;
    }
    let own = host
        .adapter()
        .and_then(|adapter| unsafe { adapter.GetDesc1() }.ok())
        .map_or(0, |description| {
            u64::try_from(description.DedicatedVideoMemory).unwrap_or(0)
        });
    OWN.store(own, Ordering::Relaxed);
    own
}

/// Takes in the room sweep's look at the card on `host` at `now`: its use,
/// its budget and the line copies are kept under, the target the kept
/// textures keep it under made of them, and the free space of the blocks
/// textures are cut from at the last sweep of their pools. With the band
/// choice the runtime's, levels taken off from the start are handed to the
/// extended panel, and with the setting on demand for this card the drops
/// move as [`Drops::after`] says, each change told.
pub fn look(host: &Host, (used, budget, line): (u64, u64, u64), now: u64) {
    if !PLACED.load(Ordering::Relaxed) {
        return;
    }
    let fixed = FIXED.load(Ordering::Relaxed);
    if fixed > 0 {
        crate::output::overlay::detail_second(fixed * QUARTERS, 0);
        return;
    }
    if !on_demand(setting(), own_memory(host)) {
        return;
    }
    let figures = Figures {
        used,
        budget,
        line,
        free: 0,
        started: 0,
        finished: 0,
        frame: 0,
    };
    let seen = Look {
        used,
        free: super::pool::card_free(),
        target: figures.target(),
        budget,
        now,
    };
    let mut state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    *state = state.capped(most_at(seen));
    let before = *state;
    let by_blocks = EMPTIED.on();
    let (after, change) = before.after_steps(seen, by_blocks, STEPS.on());
    *state = after;
    drop(state);
    crate::output::overlay::detail_second(
        after.quarters_below(),
        after.earned(after.below.max(1), by_blocks),
    );
    if after.below != before.below {
        BELOW.store(after.below, Ordering::Relaxed);
    }
    if after.quarters_below() != before.quarters_below() {
        QUARTERS_BELOW.store(after.quarters_below(), Ordering::Relaxed);
    }
    tell(change, before, after, seen);
}

/// Says `change` from `before` to `after` at `look`, with the levels then
/// taken off and the most that may be, what the drop of the levels taken
/// off before freed of the use and of what the card holds outside the
/// blocks' free space, and the card's figures.
fn tell(change: Change, before: Drops, after: Drops, look: Look) {
    let why = match change {
        Change::Same => return,
        Change::Dropped if before.below == 0 && after.quarters < QUARTERS => {
            "streamed textures are asked for a quarter of a level below the game's choice: the card's use stands over its target"
        }
        Change::Dropped if before.below == 0 => {
            "streamed textures are asked for a level below the game's choice: the card's use stands over its target"
        }
        Change::Stepped if after.quarters < QUARTERS => {
            "streamed textures are asked for another quarter of a level below the game's choice: the card's use still stands over its target"
        }
        Change::Stepped => {
            "streamed textures are asked for the whole level below the game's choice: the card's use still stands over its target, or past halfway from it to its budget"
        }
        Change::Dropped => {
            "streamed textures are asked for a second level below the game's choice: the card's use stands past halfway from its target to its budget, and the first level freed memory"
        }
        Change::Measured => {
            "a drop of streamed textures' levels freed this much of the card's use; it holds while the card needs it"
        }
        Change::Back => {
            "streamed textures are given a level back: the card's use has room for what its drop freed"
        }
        Change::Futile => {
            "streamed textures are given a level back: its drop freed too little of the card's use to keep, and it is barred until the card fills further"
        }
        Change::Retried => {
            "streamed textures are asked again for a level below the game's choice that freed too little before: a minute on, the card's use stands 128 MiB higher and past halfway from its target to its budget"
        }
    };
    let of = slot(before.below);
    let mib = |bytes: u64| bytes >> 20;
    tracing::info!(target: "d3d12", below = after.below, quarters = after.quarters_below(), most = after.most, freed_mib = mib(after.freed[of]), emptied_mib = mib(after.emptied[of]), opened_mib = mib(after.opened[of]), used_mib = mib(look.used), held_mib = mib(look.held()), free_mib = mib(look.free), target_mib = mib(look.target), budget_mib = mib(look.budget), "{why}");
}

#[cfg(test)]
mod tests {
    use super::{
        BARRED_MS, Change, Drops, HOLD_MS, Look, MARGIN, MOST_BELOW, MOST_ON_DEMAND, QUARTERS,
        SETTLE_MS, STEP_MS, band, on_demand, whole_band,
    };
    use ravana_core::graphics::TextureDetail;

    /// The band follows the game's rule: 3 less the thresholds before the
    /// first over the scaled distance, none read with none given, a NaN
    /// never over, at least 0 past the third, and the levels taken off
    /// after, at least 0.
    #[test]
    fn bands_follow_the_games_rule() {
        let thresholds = [1.0, 4.0, 16.0];
        assert_eq!(whole_band(0.25, &thresholds, 2.0, 0), 3);
        assert_eq!(whole_band(1.0, &thresholds, 2.0, 0), 2);
        assert_eq!(whole_band(5.0, &thresholds, 2.0, 0), 1);
        assert_eq!(whole_band(9.0, &thresholds, 2.0, 0), 0);
        assert_eq!(whole_band(100.0, &[], 1.0, 0), 3);
        assert_eq!(whole_band(1.0, &[f32::NAN, 4.0], 1.0, 0), 2);
        assert_eq!(whole_band(f32::NAN, &thresholds, 1.0, 0), 0);
        assert_eq!(
            whole_band(9.0, &[1.0, 2.0, 3.0, 4.0, 5.0, 100.0], 1.0, 0),
            0
        );
        assert_eq!(whole_band(0.25, &thresholds, 2.0, 1), 2);
        assert_eq!(whole_band(5.0, &thresholds, 2.0, 2), 0);
    }

    /// A level off leaves a texture within half the finest band's distance
    /// its finest band and takes every other a band coarser, two levels a
    /// quarter of the distance; never coarser than the band less the
    /// levels, with thresholds four times apart or not.
    #[test]
    fn the_nearest_keep_their_finest_level() {
        let fours = [1.0, 4.0, 16.0];
        assert_eq!(whole_band(0.2, &fours, 1.0, 1), 3);
        assert_eq!(whole_band(0.3, &fours, 1.0, 1), 2);
        assert_eq!(whole_band(2.0, &fours, 1.0, 1), 1);
        assert_eq!(whole_band(8.0, &fours, 1.0, 1), 0);
        assert_eq!(whole_band(0.05, &fours, 1.0, 2), 3);
        assert_eq!(whole_band(0.1, &fours, 1.0, 2), 2);
        assert_eq!(whole_band(0.5, &fours, 1.0, 2), 1);
        let uneven = [1.0, 1.5, 16.0];
        assert_eq!(whole_band(0.3, &uneven, 1.0, 1), 2);
        for step in 0_u16..400 {
            let d2 = f32::from(step) * 0.07;
            for below in 0..3 {
                for thresholds in [&fours[..], &uneven[..]] {
                    let plain = whole_band(d2, thresholds, 1.0, 0);
                    let banded = whole_band(d2, thresholds, 1.0, below);
                    assert!(banded >= plain.saturating_sub(below) && banded <= plain);
                }
            }
        }
    }

    /// Whole levels give the game's rule to the bit; a part of a level
    /// takes a texture a level coarser where its squared distance, scaled
    /// by the square root of two for each quarter, passes its band's
    /// threshold, so half a level takes the farther half of each band; and
    /// at every distance a part lies between the whole levels around it,
    /// one more quarter never finer, with thresholds four times apart or
    /// not.
    #[test]
    fn parts_of_levels_go_the_farthest_first() {
        let fours = [1.0, 4.0, 16.0];
        let uneven = [1.0, 2.0, 16.0, 17.0];
        let mut distances: Vec<f32> = (0_u16..400).map(|step| f32::from(step) * 0.07).collect();
        distances.extend([0.0, f32::NAN, f32::INFINITY, 1e30]);
        for thresholds in [&fours[..], &uneven[..], &[][..]] {
            for &d2 in &distances {
                for levels in 0..3 {
                    let whole = whole_band(d2, thresholds, 1.5, levels);
                    assert_eq!(
                        band(d2, thresholds, 1.5, levels * 4),
                        whole,
                        "{d2} {levels}"
                    );
                    let next = whole_band(d2, thresholds, 1.5, levels + 1);
                    let mut before = whole;
                    for part in 1..4 {
                        let banded = band(d2, thresholds, 1.5, levels * 4 + part);
                        assert!(banded <= before && banded >= next, "{d2} {levels} {part}");
                        before = banded;
                    }
                }
            }
        }
        assert_eq!(band(0.6, &fours, 1.0, 2), 2);
        assert_eq!(band(0.4, &fours, 1.0, 2), 3);
        assert_eq!(band(0.3, &fours, 1.0, 1), 3);
        assert_eq!(band(0.75, &fours, 1.0, 1), 2);
        assert_eq!(band(0.9, &uneven, 1.0, 7), 1);
    }

    /// A look at the card using `used` MiB with `free` MiB lying free in
    /// its blocks at `now` ms, its target 6,400 MiB and its budget 7,100.
    fn look(used: u64, free: u64, now: u64) -> Look {
        Look {
            used: used << 20,
            free: free << 20,
            target: 6_400 << 20,
            budget: 7_100 << 20,
            now,
        }
    }

    /// The drops after each of `looks` in turn from none, each drop judged
    /// by the fall of the use alone, with what each look changed.
    fn walk(looks: &[Look]) -> Vec<(Drops, Change)> {
        walk_judged(looks, false)
    }

    /// The drops after each of `looks` in turn from none, each drop judged
    /// with `by_blocks` counting the blocks' free space or not, with what
    /// each look changed.
    fn walk_judged(looks: &[Look], by_blocks: bool) -> Vec<(Drops, Change)> {
        let mut drops = Drops::new();
        looks
            .iter()
            .map(|&look| {
                let (after, change) = drops.after(look, by_blocks);
                drops = after;
                (after, change)
            })
            .collect()
    }

    /// The levels taken off after each step and what each step changed.
    fn changes(steps: &[(Drops, Change)]) -> Vec<(u32, Change)> {
        steps
            .iter()
            .map(|(drops, change)| (drops.below, *change))
            .collect()
    }

    /// With no target known nothing moves; over the target one level goes
    /// and is measured; past halfway to the budget a second follows only at
    /// a look after the first's measure ended with it having freed memory,
    /// is measured in turn, and is never followed by a third.
    #[test]
    fn drops_follow_the_target_and_the_budget() {
        let none = Drops::new();
        let blind = Look {
            target: 0,
            ..look(9_000, 0, 0)
        };
        assert_eq!(none.after(blind, true), (none, Change::Same));
        assert_eq!(none.after(look(6_000, 0, 0), true).0.below, 0);
        let steps = walk(&[
            look(6_500, 0, 1_000),
            look(7_200, 0, 1_000 + SETTLE_MS - 1),
            look(6_200, 0, 1_000 + SETTLE_MS - 1),
            look(7_200, 0, 1_000 + SETTLE_MS),
            look(7_200, 0, 1_000 + SETTLE_MS + 1),
            look(6_800, 0, 1_000 + 2 * SETTLE_MS),
            look(9_000, 0, 1_000 + 2 * SETTLE_MS + 1),
            look(9_000, 0, 1_000 + 10 * SETTLE_MS),
        ]);
        assert_eq!(
            changes(&steps),
            [
                (1, Change::Dropped),
                (1, Change::Same),
                (1, Change::Same),
                (1, Change::Measured),
                (2, Change::Dropped),
                (2, Change::Same),
                (2, Change::Measured),
                (2, Change::Same),
            ]
        );
        assert_eq!(steps[3].0.freed[1], 300 << 20);
        assert_eq!(steps[6].0.freed[2], 400 << 20);
        assert_eq!(steps[7].0.below, MOST_BELOW);
    }

    /// Held to one level, the looks that take a second uncapped keep the
    /// first alone, and none is taken again past it a minute on.
    #[test]
    fn capped_drops_never_take_a_second_level() {
        let mut drops = Drops::new().capped(MOST_ON_DEMAND);
        let looks = [
            look(6_500, 0, 1_000),
            look(7_200, 0, 1_000 + SETTLE_MS),
            look(7_200, 0, 1_000 + SETTLE_MS + 1),
            look(9_000, 0, 1_000 + 2 * SETTLE_MS + 1),
            look(9_000, 0, 1_000 + 10 * SETTLE_MS),
        ];
        for look in looks {
            drops = drops.after(look, false).0;
            assert!(drops.below <= MOST_ON_DEMAND, "{drops:?}");
        }
        assert_eq!(drops.below, MOST_ON_DEMAND);
        assert_eq!((drops.most, drops.cap), (MOST_ON_DEMAND, MOST_ON_DEMAND));
        assert_eq!(Drops::new().capped(2).most, MOST_BELOW);
    }

    /// The second level comes before the use reaches the budget: halfway
    /// from the target of 6,400 MiB to the budget of 7,100 is 6,750, so a
    /// use of 6,800 takes it once the first freed memory, and one of 6,700
    /// does not.
    #[test]
    fn the_second_level_comes_before_the_budget() {
        assert_eq!(look(0, 0, 0).second_line(), 6_750 << 20);
        let first = [
            look(6_600, 0, 0),
            look(6_300, 0, SETTLE_MS - 1),
            look(6_700, 0, SETTLE_MS),
        ];
        let under = walk(&[first.as_slice(), &[look(6_700, 0, SETTLE_MS + 1)]].concat());
        assert_eq!(changes(&under)[3], (1, Change::Same));
        let past = walk(&[first.as_slice(), &[look(6_800, 0, SETTLE_MS + 1)]].concat());
        assert_eq!(changes(&past)[3], (2, Change::Dropped));
    }

    /// A drop whose use falls less than it must is given back as its
    /// measure ends, though the card stays over its target and its budget,
    /// and its level is barred; so no second level follows a first that
    /// freed nothing, and a second that freed nothing goes back to the
    /// first and stays there while the bar holds.
    #[test]
    fn drops_that_free_nothing_go_back() {
        let steps = walk(&[
            look(6_500, 0, 0),
            look(6_500 - 255, 0, SETTLE_MS - 1),
            look(7_400, 0, SETTLE_MS),
            look(7_400, 0, 2 * SETTLE_MS),
            look(9_000, 0, SETTLE_MS + BARRED_MS - 1),
        ]);
        assert_eq!(
            changes(&steps),
            [
                (1, Change::Dropped),
                (1, Change::Same),
                (0, Change::Futile),
                (0, Change::Same),
                (0, Change::Same),
            ]
        );
        assert_eq!((steps[2].0.most, steps[2].0.freed[1]), (0, 255 << 20));
        assert_eq!(steps[2].0.barred, (SETTLE_MS, 7_400 << 20));
        let deeper = walk(&[
            look(6_600, 0, 0),
            look(5_000, 0, SETTLE_MS - 1),
            look(7_200, 0, SETTLE_MS),
            look(7_200, 0, SETTLE_MS + 1),
            look(7_190, 0, 2 * SETTLE_MS),
            look(7_190, 0, 2 * SETTLE_MS + 1),
            look(9_000, 0, 5 * SETTLE_MS),
        ]);
        assert_eq!(
            changes(&deeper),
            [
                (1, Change::Dropped),
                (1, Change::Same),
                (1, Change::Measured),
                (2, Change::Dropped),
                (2, Change::Same),
                (1, Change::Futile),
                (1, Change::Same),
            ]
        );
        assert_eq!(
            (deeper[5].0.most, deeper[5].0.freed[1], deeper[5].0.freed[2]),
            (1, 1_600 << 20, 10 << 20)
        );
    }

    /// A barred level is taken again a minute on at the earliest, past
    /// halfway to the budget, once the use stands 128 MiB above where it
    /// stood as the level was barred: not before the minute, not with the
    /// use risen less, and not under halfway; a retry that frees too little
    /// is barred again from where the use then stands, and a second level
    /// barred comes back the same way over a first that holds.
    #[test]
    fn barred_levels_come_back_in_a_fuller_scene() {
        let barred = walk(&[look(6_500, 0, 0), look(6_800, 0, SETTLE_MS)]);
        assert_eq!(
            changes(&barred),
            [(1, Change::Dropped), (0, Change::Futile)]
        );
        let state = barred[1].0;
        assert_eq!((state.most, state.barred), (0, (SETTLE_MS, 6_800 << 20)));
        let at = SETTLE_MS + BARRED_MS;
        for early in [
            look(7_000, 0, at - 1),
            look(6_927, 0, at),
            look(6_700, 0, 10 * at),
        ] {
            assert_eq!(state.after(early, true), (state, Change::Same));
        }
        let (again, change) = state.after(look(6_928, 0, at), true);
        assert_eq!(
            (again.below, again.most, again.barred, change),
            (1, 1, state.barred, Change::Retried)
        );
        let (barred_again, change) = again.after(look(7_000, 0, at + SETTLE_MS), true);
        assert_eq!(
            (barred_again.below, barred_again.most, change),
            (0, 0, Change::Futile)
        );
        assert_eq!(barred_again.barred, (at + SETTLE_MS, 7_000 << 20));
        let second = walk(&[
            look(6_600, 0, 0),
            look(5_000, 0, SETTLE_MS - 1),
            look(7_200, 0, SETTLE_MS),
            look(7_200, 0, SETTLE_MS + 1),
            look(7_190, 0, 2 * SETTLE_MS + 1),
            look(7_400, 0, 2 * SETTLE_MS + BARRED_MS),
            look(7_318, 0, 2 * SETTLE_MS + 1 + BARRED_MS),
        ]);
        assert_eq!(
            changes(&second)[4..],
            [(1, Change::Futile), (1, Change::Same), (2, Change::Retried)]
        );
    }

    /// A drop that freed memory goes back only once it held and the use
    /// with what it freed fits under the target with room to spare; what
    /// the card holds outside the blocks' free space is measured beside it,
    /// so levels that leave holes in blocks show as emptied though the use
    /// stands, and such a drop is not kept.
    #[test]
    fn drops_go_back_with_room_for_what_they_freed() {
        let steps = walk(&[
            look(6_600, 100, 0),
            look(5_200, 1_100, SETTLE_MS - 1),
            look(4_000, 0, SETTLE_MS),
            look(4_000, 0, HOLD_MS - 1),
            look(5_000, 0, HOLD_MS),
        ]);
        let settled = steps[2].0;
        assert_eq!(steps[2].1, Change::Measured);
        assert_eq!(
            (settled.below, settled.freed[1], settled.emptied[1]),
            (1, 1_400 << 20, 2_400 << 20)
        );
        assert_eq!((steps[3].0.below, steps[4].0.below), (1, 1));
        let room = (6_400 << 20) - (1_400 << 20) - MARGIN;
        let (back, change) = steps[4].0.after(
            Look {
                used: room,
                ..look(0, 0, HOLD_MS + 1)
            },
            false,
        );
        assert_eq!(
            (back.below, back.since, back.most, change),
            (0, HOLD_MS + 1, MOST_BELOW, Change::Back)
        );
        let holes = walk(&[
            look(6_600, 0, 0),
            look(6_600, 900, SETTLE_MS - 1),
            look(6_600, 900, SETTLE_MS),
        ]);
        assert_eq!(holes[2].1, Change::Futile);
        assert_eq!((holes[2].0.freed[1], holes[2].0.emptied[1]), (0, 900 << 20));
    }

    /// With the blocks' free space counted, a drop taken as a scene loads
    /// is kept for the bytes it emptied inside the blocks though the use
    /// went on rising: as a first start at full size went, over the
    /// target of 6,400 MiB at 6,500 with 220 MiB free in the blocks, the
    /// use rising to 6,800 while the free space rose to 650 MiB; judged by
    /// the use alone it is given back and barred for the run. Kept, the
    /// use, with what it emptied, must fit under the target before it goes
    /// back, and a second level follows past halfway to the budget.
    #[test]
    fn drops_count_what_they_emptied_in_the_blocks() {
        let loading = [
            look(6_500, 220, 0),
            look(6_650, 500, SETTLE_MS / 2),
            look(6_800, 650, SETTLE_MS - 1),
            look(6_800, 650, SETTLE_MS),
        ];
        let by_use = walk_judged(&loading, false);
        assert_eq!(by_use[3].1, Change::Futile);
        assert_eq!((by_use[3].0.below, by_use[3].0.most), (0, 0));
        let by_blocks = walk_judged(&loading, true);
        assert_eq!(
            changes(&by_blocks),
            [
                (1, Change::Dropped),
                (1, Change::Same),
                (1, Change::Same),
                (1, Change::Measured),
            ]
        );
        let kept = by_blocks[3].0;
        assert_eq!((kept.freed[1], kept.opened[1]), (0, 430 << 20));
        assert_eq!(kept.earned(1, true), 430 << 20);
        assert_eq!(kept.earned(1, false), 0);
        let (deeper, change) = kept.after(look(6_800, 650, SETTLE_MS + 1), true);
        assert_eq!((deeper.below, change), (2, Change::Dropped));
        let held = kept.after(look(5_800, 650, HOLD_MS), true);
        assert_eq!((held.0.below, held.1), (1, Change::Same));
        let room = (6_400 << 20) - (430 << 20) - MARGIN;
        let (back, change) = kept.after(
            Look {
                used: room,
                ..look(0, 650, HOLD_MS)
            },
            true,
        );
        assert_eq!((back.below, change), (0, Change::Back));
    }

    /// The quarters taken off after each of `looks` in turn from none, with
    /// quarter steps and the blocks' free space counted, and what each look
    /// changed.
    fn stepping(looks: &[Look]) -> Vec<(u32, Change)> {
        let mut drops = Drops::new();
        looks
            .iter()
            .map(|&look| {
                let (after, change) = drops.after_steps(look, true, true);
                drops = after;
                (after.quarters_below(), change)
            })
            .collect()
    }

    /// With quarter steps, a first level taken over the target and under
    /// halfway to the budget comes a quarter at a time: one more each
    /// [`STEP_MS`] while the use stands over the target, none while it
    /// stands under it, and the rest at once past halfway. Each quarter
    /// begins the level's measure again with what its parts freed before,
    /// so a part is kept for its share of what a level must free, the whole
    /// level is judged on all its quarters together, and a second level
    /// follows only a whole first that freed what a level must. Each level
    /// whole, as with the steps off, comes at once.
    #[test]
    fn first_levels_come_a_quarter_at_a_time() {
        let later = STEP_MS + SETTLE_MS;
        let steps = stepping(&[
            look(6_500, 0, 0),
            look(6_480, 0, STEP_MS - 1),
            look(6_460, 0, STEP_MS),
            look(6_300, 0, 2 * STEP_MS),
            look(6_300, 0, later),
            look(6_420, 0, later + 1),
            look(6_800, 0, later + 2),
            look(6_740, 0, later + SETTLE_MS + 1),
            look(6_740, 0, later + SETTLE_MS + 2),
            look(6_800, 0, later + SETTLE_MS + 3),
        ]);
        assert_eq!(
            steps,
            [
                (1, Change::Dropped),
                (1, Change::Same),
                (2, Change::Stepped),
                (2, Change::Same),
                (2, Change::Measured),
                (3, Change::Stepped),
                (4, Change::Stepped),
                (4, Change::Same),
                (4, Change::Measured),
                (8, Change::Dropped),
            ]
        );
        assert_eq!(
            stepping(&[look(6_800, 0, 0)]),
            [(QUARTERS, Change::Dropped)]
        );
        let kept = stepping(&[
            look(6_500, 0, 0),
            look(6_436, 0, 1),
            look(6_436, 0, SETTLE_MS),
        ]);
        assert_eq!(kept[2], (1, Change::Measured));
        let futile = stepping(&[
            look(6_500, 0, 0),
            look(6_437, 0, 1),
            look(6_437, 0, SETTLE_MS),
        ]);
        assert_eq!(futile[2], (0, Change::Futile));
        let whole = Drops::new().after(look(6_500, 0, 0), true).0;
        assert_eq!((whole.below, whole.quarters_below()), (1, QUARTERS));
    }

    /// Levels come on demand with the setting at on demand, never at all
    /// detail or by the card's memory, and at auto on a known card under
    /// 12 GB only.
    #[test]
    fn auto_follows_the_cards_own_memory() {
        assert!(on_demand(TextureDetail::OnDemand, 0));
        assert!(!on_demand(TextureDetail::All, 4 << 30));
        assert!(!on_demand(TextureDetail::Auto, 0));
        assert!(on_demand(TextureDetail::Auto, 8 << 30));
        assert!(!on_demand(TextureDetail::Auto, 12 << 30));
        assert!(!on_demand(TextureDetail::ByCard, 6 << 30));
    }
}
