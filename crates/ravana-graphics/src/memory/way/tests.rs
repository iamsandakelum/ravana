//! The caches on the card giving way with the texture detail `larp mode`:
//! their lines on the 8 GB laptop GPU and none while they keep, the line
//! that tells what gave way, and a climb of the game's use on a simulated
//! full card, each cache giving way by its own rule before the use reaches
//! the target, so that nothing spills.

use ravana_core::graphics::TextureDetail;

use super::{
    CACHES, Cache, PRESS_MS, PRESSED, TESTED, aims, gives_way, line, line_on, press, told,
};
use crate::memory::heaps::{self, Place};
use crate::resource::tokens::Figures;
use crate::resource::{pool, room};
use crate::structures::evict;
use crate::video;

/// A mebibyte.
const MIB: u64 = 1 << 20;

/// The bytes of a texture block of the card's pool at its default size.
const BLOCK: u64 = 64 * MIB;

/// The tables of buffers of the card's memory, each keeping its own spare
/// heap.
const TABLES: u64 = 3;

/// How far the game's own use climbs a sweep in [`a_full_card`].
const STEP: u64 = 16 * MIB;

/// The budget Windows gives the 8 GB laptop GPU.
const WINDOWS_BUDGET: u64 = 7_123 * MIB;

/// The budget Ravana plans for on the 8 GB laptop GPU with the texture
/// detail `larp mode`: what Windows gives it less the 512 MiB it keeps free.
fn laptop() -> u64 {
    video::planned(WINDOWS_BUDGET, 8_031 * MIB, TextureDetail::ByCard, None)
}

/// On the 8 GB laptop GPU the kept textures keep the card under 5,949 MiB
/// with a reserve of 413, and the caches give way past 5,536, 5,640, 5,743
/// and 5,846 MiB in their order, every line under that target, itself under
/// the room's target of 6,197 and the budget of 6,611; while the caches
/// keep none gives way however full the card, nor with no budget known.
#[test]
fn the_caches_give_way_in_their_order() {
    let budget = laptop();
    let aims = aims(budget);
    assert_eq!((aims.0 / MIB, aims.1 / MIB), (5_949, 413));
    let lines = CACHES.map(|cache| line(cache, aims) / MIB);
    assert_eq!(lines, [5_536, 5_640, 5_743, 5_846]);
    assert!(lines.is_sorted() && line(Cache::Structures, aims) < aims.0);
    assert!(aims.0 < room::target_of(budget) && room::target_of(budget) < budget);
    for cache in CACHES {
        assert_eq!(line_on(cache, budget), None);
        assert!(!gives_way(cache, budget, budget));
    }
    TESTED.set(true);
    for cache in CACHES {
        let line = line(cache, aims);
        assert_eq!(line_on(cache, budget), Some(line));
        assert!(!gives_way(cache, line, budget));
        assert!(gives_way(cache, line + 1, budget));
        assert_eq!(line_on(cache, 0), None);
    }
    TESTED.set(false);
}

/// A press has the spares give way for five seconds whatever the card's
/// use and the texture detail, and no other cache; once it ends they keep
/// again.
#[test]
fn a_press_has_the_spares_give_way() {
    let budget = laptop();
    PRESSED.set(0);
    assert!(!gives_way(Cache::Spares, budget, budget));
    let before = room::now_ms();
    press();
    assert!(PRESSED.get() >= before + PRESS_MS);
    assert!(gives_way(Cache::Spares, 0, budget));
    assert!(gives_way(Cache::Spares, 0, 0));
    for cache in [Cache::Kept, Cache::Blocks, Cache::Structures] {
        assert!(!gives_way(cache, budget, budget));
    }
    PRESSED.set(room::now_ms());
    assert!(!gives_way(Cache::Spares, budget, budget));
    PRESSED.set(0);
}

/// The line names each cache that let anything go with its count and MiB,
/// in their order, and leaves the rest out.
#[test]
fn the_line_tells_what_gave_way() {
    let gave = [[3, 384 * MIB], [0, 0], [2, 40 * MIB], [5, 120 * MIB]];
    assert_eq!(
        told(&gave),
        "spares 3 (384 MiB), blocks 2 (40 MiB), structures 5 (120 MiB)"
    );
}

/// What a simulated full card holds besides the game's own use, cache by
/// cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Held {
    /// Empty heaps of buffers, one at most in each of the card's tables.
    heaps: u64,
    /// Empty texture blocks.
    blocks: u64,
    /// The bytes of the kept whole levels.
    kept: u64,
    /// Texture blocks half full, each giving its free half back as it
    /// leaves.
    half_full: u64,
    /// The bytes of the bottom levels no top level names.
    structures: u64,
}

impl Held {
    /// The bytes held in all.
    const fn bytes(self) -> u64 {
        self.heaps * heaps::HEAP
            + self.blocks * BLOCK
            + self.kept
            + self.half_full * BLOCK / 2
            + self.structures
    }

    /// What each cache holds, in [`CACHES`]' order: the spares, the kept
    /// levels, the half-full blocks and the bottom levels.
    const fn by_cache(self) -> [u64; 4] {
        [
            self.heaps * heaps::HEAP + self.blocks * BLOCK,
            self.kept,
            self.half_full,
            self.structures,
        ]
    }
}

/// One sweep of a simulated full card of `budget` bytes, the game using
/// `base` bytes and the caches `held`, each cache's own rule at the card's
/// use, the game's and theirs: the empty heaps each table keeps
/// (`heaps::spares_for`), the empty blocks the pool keeps
/// (`pool::kept_for`), the kept levels kept only up to their line
/// ([`Figures::kept_line`]), the half-full blocks that leave a sweep past
/// the line blocks leave from (`pool::leave_line`, `pool::leave_most`), and
/// the bottom levels left once what the card's use asks went
/// (`evict::excess_at`). What the caches hold after it.
fn sweep(budget: u64, base: u64, held: Held) -> Held {
    let used = base + held.bytes();
    let giving = gives_way(Cache::Spares, used, budget);
    let over = pool::over(used, budget);
    let spares = heaps::spares_for(Place::Card, (over, false, giving), true, 1);
    let blocks = pool::kept_for(Some((used, budget)), false, false, true).0;
    let figures = Figures {
        used,
        budget,
        line: room::card_line(budget),
        ..Figures::default()
    };
    let line = pool::leave_line(budget);
    let leaving = if used > line {
        pool::leave_most(Some(used - line), 0, 0, false)
    } else {
        0
    };
    let structures_line = line_on(Cache::Structures, budget);
    let excess = evict::excess_at(
        used,
        (room::target_of(budget), budget),
        held.structures,
        structures_line,
    );
    Held {
        heaps: held.heaps.min(TABLES * u64::try_from(spares).unwrap()),
        blocks: held.blocks.min(u64::try_from(blocks).unwrap()),
        kept: if used > figures.kept_line() {
            0
        } else {
            held.kept
        },
        half_full: held
            .half_full
            .saturating_sub(u64::try_from(leaving).unwrap()),
        structures: held.structures.saturating_sub(excess),
    }
}

/// A simulated full card, the 8 GB laptop GPU with the texture detail
/// `larp mode`: its spare heaps of buffers and texture block, 600 MiB of
/// kept levels, four texture blocks half full and 400 MiB of bottom levels
/// no top level names, 1,576 MiB in all, which with the game's own use at
/// the target would take the card past the budget Windows gives it.
const fn a_full_card() -> Held {
    Held {
        heaps: TABLES,
        blocks: 1,
        kept: 600 * MIB,
        half_full: 4,
        structures: 400 * MIB,
    }
}

/// Under a simulated full card ([`a_full_card`]): as the game's own use
/// climbs from 3,900 MiB to the kept textures' target, 16 MiB a sweep, each
/// cache gives way by its own rule within a sweep of passing its line, in
/// their order, the spares, the kept levels, the blocks, then the bottom
/// levels, and all have given way by the target; the card's use never
/// passes the target at any sweep, so never the budget, past which Windows
/// would move memory to the PC's, and nothing spills. Kept on top of the
/// game's use at the target, what the caches held would take the card past
/// the budget Windows gives it.
#[test]
fn under_a_full_card_the_caches_give_way_and_nothing_spills() {
    TESTED.set(true);
    let budget = laptop();
    let aims = aims(budget);
    let full = a_full_card();
    assert!(aims.0 + full.bytes() > WINDOWS_BUDGET);
    let mut held = full;
    let mut gave = [None; 4];
    let mut base = 3_900 * MIB;
    while base <= aims.0 {
        let used = base + held.bytes();
        assert!(
            used <= aims.0,
            "{} MiB used at {} MiB",
            used / MIB,
            base / MIB
        );
        let after = sweep(budget, base, held);
        for (at, (before, now)) in held
            .by_cache()
            .into_iter()
            .zip(after.by_cache())
            .enumerate()
        {
            if now < before && gave[at].is_none() {
                gave[at] = Some(used);
            }
        }
        held = after;
        base += STEP;
    }
    assert_eq!(held.bytes(), 0);
    let gave = gave.map(Option::unwrap);
    for (cache, used) in CACHES.into_iter().zip(gave) {
        let line = line(cache, aims);
        assert!(used > line && used <= line + STEP, "{}", cache.name());
    }
    TESTED.set(false);
}
