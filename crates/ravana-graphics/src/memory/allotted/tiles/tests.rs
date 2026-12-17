//! Tiles of reserved large buffers: the tiles a byte range reaches, the
//! pool's tiles taken from its fullest heap and free again once the copy
//! queue has passed their mapping to no memory, its empty heaps let go but
//! one, and a buffer's tiles held, mapped at the next send, mapped to no
//! memory once no allotment has reached them for the idle time, or given
//! back at once when never mapped; and the heaps made for an allotment
//! wider than a heap kept for it until, with the pool's free tiles, they
//! hold every tile it wants, so the rounds of its making end; and an AMD
//! card's large buffers made whole while its switch is on.

use super::{HEAP_BYTES, HEAP_TILES, Pool, TILE, Tiles, made_whole, reach};

/// A range reaches the tiles of its first and its last byte, one byte at
/// least.
#[test]
fn a_range_reaches_the_tiles_of_its_ends() {
    assert_eq!(reach(0, 256), (0, 0));
    assert_eq!(reach(0, 0), (0, 0));
    assert_eq!(reach(TILE - 256, 512), (0, 1));
    assert_eq!(reach(TILE, TILE), (1, 1));
    assert_eq!(reach(3 * TILE - 1, 2), (2, 3));
    assert_eq!(HEAP_BYTES, TILE * u64::from(HEAP_TILES));
}

/// The pool cuts tiles from its fullest heap with one free, a resting tile
/// is free once the copy queue has passed its value, and of the heaps all
/// of whose tiles are free every one but the first goes.
#[test]
fn the_pool_cuts_the_fullest_heap_and_lets_empty_ones_go() {
    let mut pool: Pool<u32> = Pool::default();
    assert_eq!(pool.take(), None);
    pool.add(1);
    pool.add(2);
    assert_eq!(pool.free(), 2 * HEAP_TILES);
    let first = pool.take().expect("no tile from two heaps");
    let second = pool.take().expect("no second tile");
    assert_eq!(first.heap, second.heap, "a tile came from the emptier heap");
    assert_eq!(pool.memory(first).map(|(heap, _)| heap), Some(1));
    pool.rest(5, first);
    pool.rest(9, second);
    assert_eq!(pool.settle(4).len(), 0);
    assert_eq!(pool.free(), 2 * HEAP_TILES - 2);
    assert_eq!(pool.settle(5).len(), 0);
    assert_eq!(pool.free(), 2 * HEAP_TILES - 1);
    assert_eq!(pool.settle(9).len(), 1);
    assert_eq!((pool.heaps(), pool.free()), (1, HEAP_TILES));
    pool.add(3);
    assert_eq!(pool.heaps(), 2);
}

/// A buffer's tiles: those an allotment reaches take the pool's tiles and
/// are mapped at the next send; a tile still reached by another stays; one
/// no allotment reaches is mapped to no memory only once the idle time has
/// passed and nothing reached it again since; one never mapped gives its
/// tile back at once; and nothing is held where the pool is short.
#[test]
fn tiles_are_mapped_where_reached_and_let_go_once_idle() {
    let idle = 2_000;
    let mut pool: Pool<u32> = Pool::default();
    let mut tiles = Tiles::new();
    assert!(!tiles.hold((0, 1), &mut pool), "held with no heap");
    assert_eq!(tiles.figures(), (0, 0, 0));
    pool.add(7);
    assert!(tiles.hold((0, 1), &mut pool));
    assert!(tiles.hold((0, 0), &mut pool));
    assert_eq!(tiles.wanting((0, 2)), 1);
    assert_eq!(pool.free(), HEAP_TILES - 2);
    let (map, unmap) = tiles.due(0, idle);
    assert_eq!(
        map.iter().map(|&(tile, _)| tile).collect::<Vec<_>>(),
        [0, 1]
    );
    assert_eq!(unmap, Vec::new());
    assert_eq!(tiles.figures(), (2, 2, 2));
    tiles.give((0, 1), 100, &mut pool);
    assert_eq!(tiles.figures(), (1, 2, 2));
    assert_eq!(tiles.due(100 + idle - 1, idle), (Vec::new(), Vec::new()));
    let (_, unmap) = tiles.due(100 + idle, idle);
    assert_eq!(unmap.iter().map(|&(tile, _)| tile).collect::<Vec<_>>(), [1]);
    assert_eq!(tiles.figures(), (1, 1, 1));
    tiles.give((0, 0), 200, &mut pool);
    assert!(tiles.hold((0, 0), &mut pool));
    assert_eq!(
        tiles.due(200 + idle, idle),
        (Vec::new(), Vec::new()),
        "a tile reached again went"
    );
    assert!(tiles.hold((5, 6), &mut pool));
    let before = pool.free();
    tiles.give((5, 6), 300, &mut pool);
    assert_eq!(
        pool.free(),
        before + 2,
        "unmapped tiles were not given back"
    );
    assert_eq!(tiles.due(300 + idle, idle), (Vec::new(), Vec::new()));
}

/// The rounds of a making as `make` runs them, each settling the pool
/// first and then holding `reach` with the heaps made so far, numbered on
/// from `next`, a round making as many heaps as the tiles lacking fill: the
/// rounds taken until the tiles were held, none after ten.
fn rounds_until_held(
    pool: &mut Pool<u32>,
    tiles: &mut Tiles,
    reach: (u32, u32),
    mut next: u32,
) -> Option<u32> {
    let mut made = Vec::new();
    for round in 1..=10 {
        let _ = pool.settle(u64::MAX);
        match tiles.hold_with(reach, pool, &mut made) {
            Ok(()) => return Some(round),
            Err(short) => {
                for _ in 0..short.div_ceil(HEAP_TILES) {
                    made.push(next);
                    next += 1;
                }
            }
        }
    }
    None
}

/// An allotment wanting more tiles than a heap holds past the pool's free
/// ones, from an empty pool or one keeping an empty heap, holds its tiles
/// in the round after its heaps are made, every tile it reaches given
/// memory: the settle each round begins with, which lets go of every empty
/// heap but one, never meets a heap made for it, as those go into the pool
/// only once they suffice. A hold still short keeps the heaps made and
/// leaves the pool as it was.
#[test]
fn heaps_made_for_a_wide_allotment_stay_until_it_holds() {
    for (kept, wide) in [
        (false, HEAP_TILES + 17),
        (true, HEAP_TILES + 17),
        (false, 3 * HEAP_TILES + 1),
        (true, 1024),
    ] {
        let mut pool: Pool<u32> = Pool::default();
        if kept {
            pool.add(0);
        }
        let mut tiles = Tiles::new();
        let reach = (0, wide - 1);
        let rounds = rounds_until_held(&mut pool, &mut tiles, reach, 1);
        assert_eq!(rounds, Some(2), "{wide} tiles, an empty heap kept: {kept}");
        assert_eq!(tiles.wanting(reach), 0);
        assert_eq!(tiles.figures().1, u64::from(wide));
        assert_eq!(pool.heaps(), u64::from(wide.div_ceil(HEAP_TILES)));
    }
    let mut pool: Pool<u32> = Pool::default();
    let mut tiles = Tiles::new();
    let mut made = vec![1];
    assert_eq!(
        tiles.hold_with((0, HEAP_TILES + 5), &mut pool, &mut made),
        Err(6)
    );
    assert_eq!(
        (made.len(), pool.heaps(), tiles.figures()),
        (1, 0, (0, 0, 0))
    );
    made.push(2);
    assert_eq!(
        tiles.hold_with((0, HEAP_TILES + 5), &mut pool, &mut made),
        Ok(())
    );
    assert_eq!((made.len(), pool.free()), (0, HEAP_TILES - 6));
}

/// An AMD card makes its large buffers of allotments whole while
/// `RAVANA_AMD_WHOLE_ALLOTMENTS` is on, and reserves them with it at 0, as
/// every other card does whatever it says.
#[test]
fn an_amd_card_makes_its_large_buffers_whole() {
    assert!(made_whole(true, true));
    assert!(!made_whole(true, false));
    assert!(!made_whole(false, true));
    assert!(!made_whole(false, false));
}
