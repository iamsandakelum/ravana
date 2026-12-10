//! Tiles of reserved large buffers: the tiles a byte range reaches, the
//! pool's tiles taken from its fullest heap and free again once the copy
//! queue has passed their mapping to no memory, its empty heaps let go but
//! one, and a buffer's tiles held, mapped at the next send, mapped to no
//! memory once no allotment has reached them for the idle time, or given
//! back at once when never mapped.

use super::{HEAP_BYTES, HEAP_TILES, Pool, TILE, Tiles, reach};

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
    assert_eq!(pool.settle(4), 0);
    assert_eq!(pool.free(), 2 * HEAP_TILES - 2);
    assert_eq!(pool.settle(5), 0);
    assert_eq!(pool.free(), 2 * HEAP_TILES - 1);
    assert_eq!(pool.settle(9), 1);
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
