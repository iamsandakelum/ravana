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
//! `RAVANA_TEXTURE_DETAIL`: unset, the game's own band choice stays; at
//! `on-demand` one level is taken off while the card's use stands over the
//! target the kept textures keep it under, a second while it stands over
//! its budget a while after the first, each given back once the use, with
//! what that drop freed, fits under the target with room to spare and the
//! drop has held a while; `auto` is `all` on a card with 12 GB of memory
//! of its own or more and `on-demand` below it; `all` takes nothing off.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use ravana_core::graphics::TextureDetail;
use ravana_core::switches::Text;

use super::tokens::Figures;
use crate::host::Host;

/// `RAVANA_TEXTURE_DETAIL`: `auto`, `all` or `on-demand`; unset, the game's
/// own band choice.
static DETAIL: Text = Text::new("RAVANA_TEXTURE_DETAIL");

/// The most levels taken off: the bands are four and the coarsest stays.
pub const MOST_BELOW: u32 = 2;

/// How long a drop holds before it is given back, in milliseconds.
pub const HOLD_MS: u64 = 20_000;

/// How long the first drop holds before a second may follow it, and the
/// window after a drop in which what it freed is measured.
pub const SETTLE_MS: u64 = 10_000;

/// The room under the target a drop given back must leave, with what it
/// freed.
pub const MARGIN: u64 = 256 << 20;

/// Levels taken off now.
static BELOW: AtomicU32 = AtomicU32::new(0);

/// Whether the band choice is the runtime's.
static PLACED: AtomicBool = AtomicBool::new(false);

/// The card's memory of its own, once read; 0 before.
static OWN: AtomicU64 = AtomicU64::new(0);

/// Where the on-demand drops stand.
static STATE: Mutex<Drops> = Mutex::new(Drops::new());

/// The on-demand drops: the levels taken off, when they last changed, the
/// card's use as the last drop began, the least use seen in its first
/// [`SETTLE_MS`], and the bytes each drop freed, by its level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Drops {
    /// The levels taken off.
    pub below: u32,
    /// When they last changed, in milliseconds.
    pub since: u64,
    /// The card's use as the last drop began.
    pub began: u64,
    /// The least use seen in its first [`SETTLE_MS`].
    pub least: u64,
    /// The bytes each drop freed, by the levels it took off.
    pub freed: [u64; 3],
}

/// One look at the card: its use, the target the kept textures keep it
/// under, its budget, and when, in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Look {
    /// The bytes in use.
    pub used: u64,
    /// The target; 0 for none known.
    pub target: u64,
    /// The budget.
    pub budget: u64,
    /// When.
    pub now: u64,
}

impl Drops {
    /// No drop.
    pub const fn new() -> Self {
        Self {
            below: 0,
            since: 0,
            began: 0,
            least: 0,
            freed: [0; 3],
        }
    }

    /// The drops after `look`: one more level while the use stands over the
    /// target with none taken off, or over the budget with one taken off
    /// for [`SETTLE_MS`]; one less once the last held [`HOLD_MS`] and the
    /// use, with what that drop freed, fits [`MARGIN`] under the target.
    /// What a drop freed is the fall of the use from its start to the least
    /// seen within [`SETTLE_MS`] of it, kept after. No target known changes
    /// nothing.
    #[must_use]
    pub const fn after(self, look: Look) -> Self {
        if look.target == 0 {
            return self;
        }
        let held = look.now.saturating_sub(self.since);
        let level = slot(self.below);
        let measuring = self.below > 0 && held < SETTLE_MS;
        let least = if measuring && look.used < self.least {
            look.used
        } else {
            self.least
        };
        let mut freed = self.freed;
        if measuring {
            freed[level] = self.began.saturating_sub(least);
        }
        let deeper = (self.below == 0 && look.used > look.target)
            || (self.below == 1 && look.used > look.budget && held >= SETTLE_MS);
        if deeper && self.below < MOST_BELOW {
            return Self {
                below: self.below + 1,
                since: look.now,
                began: look.used,
                least: look.used,
                freed,
            };
        }
        let fits = look
            .used
            .saturating_add(freed[level])
            .saturating_add(MARGIN)
            <= look.target;
        if self.below > 0 && held >= HOLD_MS && fits {
            return Self {
                below: self.below - 1,
                since: look.now,
                began: look.used,
                least: look.used,
                freed,
            };
        }
        Self {
            least,
            freed,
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

/// The place of a drop of `below` levels among the bytes drops freed.
const fn slot(below: u32) -> usize {
    match below {
        0 => 0,
        1 => 1,
        _ => 2,
    }
}

/// The setting `RAVANA_TEXTURE_DETAIL` names; none when it is unset or
/// names no setting, the game's own band choice then staying.
pub fn asked() -> Option<TextureDetail> {
    DETAIL.get().and_then(|text| text.parse().ok())
}

/// Whether levels come on demand with `setting` on a card of `own` bytes
/// of memory of its own, 0 for not known yet: never with `all`, always
/// with `on-demand`, and with `auto` on a known card under 12 GB.
pub const fn on_demand(setting: TextureDetail, own: u64) -> bool {
    match setting {
        TextureDetail::Auto if own == 0 => false,
        _ => setting.on_demand(own),
    }
}

/// The levels below the game's choice every streamed texture is asked for
/// now; read at every band the game chooses.
pub fn below() -> u32 {
    BELOW.load(Ordering::Relaxed)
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
/// textures keep it under made of them. With the band choice the
/// runtime's and the setting on demand for this card, the drops move as
/// [`Drops::after`] says, a change told.
pub fn look(host: &Host, (used, budget, line): (u64, u64, u64), now: u64) {
    if !PLACED.load(Ordering::Relaxed) {
        return;
    }
    let Some(setting) = asked() else {
        return;
    };
    if !on_demand(setting, own_memory(host)) {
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
    let target = figures.target();
    let mut state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    let before = *state;
    *state = before.after(Look {
        used,
        target,
        budget,
        now,
    });
    if state.below != before.below {
        BELOW.store(state.below, Ordering::Relaxed);
        tracing::info!(target: "d3d12", below = state.below, used_mib = used >> 20, target_mib = target >> 20, budget_mib = budget >> 20, freed_mib = before.freed[slot(before.below)] >> 20, "streamed textures are asked for levels below the game's choice");
    }
}

#[cfg(test)]
mod tests {
    use super::{Drops, HOLD_MS, Look, MARGIN, MOST_BELOW, SETTLE_MS, on_demand};
    use ravana_core::graphics::TextureDetail;

    /// A look at the card using `used` MiB at `now` ms, its target 6,400
    /// MiB and its budget 7,100.
    fn look(used: u64, now: u64) -> Look {
        Look {
            used: used << 20,
            target: 6_400 << 20,
            budget: 7_100 << 20,
            now,
        }
    }

    /// With no target known nothing moves; over the target one level goes,
    /// over the budget a second only once the first settled, and never a
    /// third.
    #[test]
    fn drops_follow_the_target_and_the_budget() {
        let none = Drops::new();
        let blind = Look {
            target: 0,
            ..look(9_000, 0)
        };
        assert_eq!(none.after(blind), none);
        assert_eq!(none.after(look(6_000, 0)).below, 0);
        let first = none.after(look(6_500, 1_000));
        assert_eq!((first.below, first.since), (1, 1_000));
        let early = first.after(look(7_200, 1_000 + SETTLE_MS - 1));
        assert_eq!(early.below, 1);
        let second = early.after(look(7_200, 1_000 + SETTLE_MS));
        assert_eq!(second.below, 2);
        let third = second.after(look(9_000, 1_000 + 4 * SETTLE_MS));
        assert_eq!(third.below, MOST_BELOW);
    }

    /// A drop goes back only once it held and the use with what it freed,
    /// the fall seen while it settled, fits under the target with room to
    /// spare.
    #[test]
    fn drops_go_back_with_room_for_what_they_freed() {
        let first = Drops::new().after(look(6_600, 0));
        let fallen = first.after(look(5_200, SETTLE_MS - 1));
        assert_eq!(fallen.freed[1], 1_400 << 20);
        let settled = fallen.after(look(4_000, SETTLE_MS));
        assert_eq!((settled.below, settled.freed[1]), (1, 1_400 << 20));
        assert_eq!(settled.after(look(4_000, HOLD_MS - 1)).below, 1);
        let crowded = settled.after(look(5_000, HOLD_MS));
        assert_eq!(crowded.below, 1);
        let room = (6_400 << 20) - (1_400 << 20) - MARGIN;
        let back = crowded.after(Look {
            used: room,
            ..look(0, HOLD_MS + 1)
        });
        assert_eq!((back.below, back.since), (0, HOLD_MS + 1));
    }

    /// Levels come on demand with the setting at on demand, never at all
    /// detail, and at auto on a known card under 12 GB only.
    #[test]
    fn auto_follows_the_cards_own_memory() {
        assert!(on_demand(TextureDetail::OnDemand, 0));
        assert!(!on_demand(TextureDetail::All, 4 << 30));
        assert!(!on_demand(TextureDetail::Auto, 0));
        assert!(on_demand(TextureDetail::Auto, 8 << 30));
        assert!(!on_demand(TextureDetail::Auto, 12 << 30));
    }
}
