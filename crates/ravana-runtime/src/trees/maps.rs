//! The map streaming's requests for tree meshes, grown to reach as far as
//! the meshes now do. A cold approach first tests the camera against one
//! sphere per map (the point query, `+0x1099DD0`): lengthening the
//! meshes' distances alone helps only while a mesh's map is loaded. The
//! query is handed a copy of the fields of the map grid it reads, whose
//! column of squared radii is a copy of the game's with each tree mesh
//! map's grown; nothing of the game's is written. Each thread keeps its
//! copy and makes it again when the map changes: its bounds written or a
//! slot classed again (a count the caller keeps), a slot taken or freed,
//! its count or a column moved.

use super::reach::{SAME, request};
use super::read;

/// In the grid: its store.
const STORE: usize = 0x08;

/// In the grid: the slots' flags, two bytes a slot, the group in their
/// top seven bits.
const FLAGS: usize = 0x18;

/// In the grid: a byte the query takes another way with where it is 1.
const OTHER_WAY: usize = 0x24;

/// In the grid: the slots, four bytes.
const COUNT: usize = 0x4C;

/// In the grid: the columns the spheres' test reads, the last the squared
/// radii.
const COLUMNS: [usize; 4] = [0x50, 0x60, 0x70, 0x80];

/// In the grid: the squared radii, eight lanes a block.
const RADII: usize = 0x80;

/// The grid's eight-byte words the query reads besides the radii: the
/// store, the flags, the word holding [`OTHER_WAY`], the word holding the
/// count, three columns and the groups' mask.
const READ: [usize; 8] = [0x08, 0x18, 0x20, 0x48, 0x50, 0x60, 0x70, 0x108];

/// The grid's eight-byte words copied.
const WORDS: usize = 34;

/// In the store: its records, [`RECORD_BYTES`] a slot.
const RECORDS: usize = 0x38;

/// In the store: a record's bytes, four bytes.
const STRIDE: usize = 0x40;

/// In the store: the slots it holds room for, four bytes.
const ROOM: usize = 0x44;

/// In the store: the bitmap of slots in use.
const USED: usize = 0x60;

/// A record's bytes.
const RECORD_BYTES: u32 = 0x30;

/// In a record: its kind, four bytes.
const KIND: usize = 0x20;

/// In a record: its layout, four bytes.
const LAYOUT: usize = 0x28;

/// The kind and layout of a tree mesh map's record: 0x401 alone is an
/// instanced prop's too.
const TREE_MESHES: (u32, u32) = (0x0208_23FF, 0x401);

/// The group of the trees' maps, in a slot's flags past [`GROUP_SHIFT`].
const TREES: u16 = 4;

/// Where a slot's group starts in its flags.
const GROUP_SHIFT: u16 = 9;

/// The most slots the query numbers, in 22 bits.
const MOST_SLOTS: usize = 0x3F_FFFF;

/// Eight squared radii, a block of the column.
#[repr(C, align(32))]
#[derive(Debug, Clone, Copy, PartialEq)]
struct Radii([f32; 8]);

/// The copy of the grid handed to the query.
#[repr(C, align(16))]
#[derive(Debug)]
pub(super) struct Grid([usize; WORDS]);

impl Grid {
    /// Its address.
    pub(super) fn address(&self) -> usize {
        self.0.as_ptr().addr()
    }
}

/// What a copy of the radii was made from.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Made {
    /// The map's changes counted.
    revision: usize,
    /// The multiple, as bits.
    multiple: u32,
    /// The slots.
    count: usize,
    /// The store's records.
    records: usize,
    /// The store's bitmap.
    used: usize,
    /// The grid's flags.
    flags: usize,
    /// The grid's radii.
    radii: usize,
}

/// A thread's copy of the radii, and what it was made from.
#[derive(Debug, Default)]
pub(super) struct Requests {
    /// What it was made from.
    made: Option<Made>,
    /// The bitmap's bytes it was made with.
    used: Vec<u8>,
    /// The radii, the tree mesh maps' grown.
    grown: Vec<Radii>,
    /// The tree mesh maps grown.
    trees: usize,
}

/// Whether slot `slot` of the store at `store` is in use and a tree mesh
/// map's.
///
/// # Safety
///
/// `store` is the map store, whose records and bitmap hold `slot`.
unsafe fn tree_meshes(store: usize, slot: usize) -> bool {
    let used = unsafe { read::<usize>(store + USED) };
    let bits = unsafe { read::<u8>(used + slot / 8) };
    if bits & (1 << (slot % 8)) == 0 {
        return false;
    }
    let record = unsafe { read::<usize>(store + RECORDS) } + slot * RECORD_BYTES as usize;
    let kind = unsafe { read::<u32>(record + KIND) };
    let layout = unsafe { read::<u32>(record + LAYOUT) };
    (kind, layout) == TREE_MESHES
}

/// What the radii of the grid at `grid`, of the store at `store`, would be
/// made from at the `revision` of the map's changes and `multiple`; none
/// for a grid the query reads otherwise or one not as known.
///
/// # Safety
///
/// `grid` is a live map grid.
unsafe fn made_from(grid: usize, store: usize, revision: usize, multiple: f32) -> Option<Made> {
    let word = |offset: usize| unsafe { read::<usize>(grid + offset) };
    let count = usize::try_from(unsafe { read::<u32>(grid + COUNT) }).ok()?;
    let other = unsafe { read::<u8>(grid + OTHER_WAY) };
    if count == 0 || count > MOST_SLOTS || other != 0 || word(STORE) != store {
        return None;
    }
    let stride = unsafe { read::<u32>(store + STRIDE) };
    let room = usize::try_from(unsafe { read::<u32>(store + ROOM) }).ok()?;
    let records = unsafe { read::<usize>(store + RECORDS) };
    let used = unsafe { read::<usize>(store + USED) };
    if stride != RECORD_BYTES || count > room || records == 0 || used == 0 {
        return None;
    }
    if word(FLAGS) == 0 || COLUMNS.iter().any(|&column| word(column) == 0) {
        return None;
    }
    Some(Made {
        revision,
        multiple: multiple.to_bits(),
        count,
        records,
        used,
        flags: word(FLAGS),
        radii: word(RADII),
    })
}

/// The copy of the grid at `grid`, of the map store at `store`, for the
/// query, its radii grown by `multiple` at the `revision` of the map's
/// changes, the radii kept in `requests`; none where the multiple is 1,
/// the grid is read otherwise or no tree mesh map is in it.
///
/// # Safety
///
/// `grid` is the map store's live grid, which the query reads on this
/// thread while the copy lives.
pub(super) unsafe fn widened(
    grid: usize,
    store: usize,
    multiple: f32,
    revision: usize,
    requests: &mut Requests,
) -> Option<Grid> {
    if multiple <= SAME {
        return None;
    }
    let made = unsafe { made_from(grid, store, revision, multiple) }?;
    let bytes = made.count.div_ceil(8);
    let used = std::ptr::with_exposed_provenance::<u8>(made.used);
    let used = unsafe { std::slice::from_raw_parts(used, bytes) };
    if requests.made != Some(made) || requests.used != used {
        let blocks = made.count.div_ceil(8);
        let radii = std::ptr::with_exposed_provenance::<Radii>(made.radii);
        requests.grown.clear();
        requests
            .grown
            .extend_from_slice(unsafe { std::slice::from_raw_parts(radii, blocks) });
        let mut trees = 0;
        for slot in 0..made.count {
            let flags = unsafe { read::<u16>(made.flags + slot * 2) };
            if flags >> GROUP_SHIFT == TREES && unsafe { tree_meshes(store, slot) } {
                let lane = &mut requests.grown[slot / 8].0[slot % 8];
                *lane = request(*lane, multiple);
                trees += 1;
            }
        }
        requests.used.clear();
        requests.used.extend_from_slice(used);
        requests.trees = trees;
        requests.made = Some(made);
    }
    if requests.trees == 0 {
        return None;
    }
    let mut copy = Grid([0; WORDS]);
    for offset in READ {
        copy.0[offset / 8] = unsafe { read::<usize>(grid + offset) };
    }
    copy.0[RADII / 8] = requests.grown.as_ptr().addr();
    Some(copy)
}

/// The tree mesh maps the last copy grew.
pub(super) const fn grown(requests: &Requests) -> usize {
    requests.trees
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::{Radii, Requests, WORDS, widened};

    /// A fixture of a store and its grid: nine slots, the eight lanes of a
    /// block of radii and the next.
    struct Map {
        /// The store's words.
        store: [usize; 16],
        /// The records, twelve words each.
        records: [[u32; 12]; 9],
        /// The bitmap.
        used: [Cell<u8>; 2],
        /// The flags.
        flags: [Cell<u16>; 9],
        /// A column of the grid's.
        column: [f32; 16],
        /// The game's radii.
        radii: [Radii; 2],
        /// The grid's words.
        grid: [usize; WORDS],
    }

    impl Map {
        /// Nine tree mesh maps but the second, whose layout differs, and
        /// the third, whose kind does; the fourth in another group; slots
        /// 0 to 8 in use but the fourth.
        fn new() -> Box<Self> {
            let mut map = Box::new(Self {
                store: [0; 16],
                records: [[0; 12]; 9],
                used: [Cell::new(0xF7), Cell::new(1)],
                flags: [const { Cell::new(0x800) }; 9],
                column: [0.0; 16],
                radii: [Radii([41_516.45; 8]); 2],
                grid: [0; WORDS],
            });
            for record in &mut map.records {
                record[8] = 0x0208_23FF;
                record[10] = 0x401;
            }
            map.records[1][10] = 0x402;
            map.records[2][8] = 0x0200_1FFE;
            map.flags[4].set(0xA00);
            map.store[7] = map.records.as_ptr().addr();
            map.store[8] = (9 << 32) | 0x30;
            map.store[12] = map.used.as_ptr().addr();
            map.grid[1] = map.store.as_ptr().addr();
            map.grid[3] = map.flags.as_ptr().addr();
            map.grid[9] = 9 << 32;
            map.grid[10..=14].fill(map.column.as_ptr().addr());
            map.grid[16] = map.radii.as_ptr().addr();
            map
        }

        /// The copy for `multiple` with `requests`.
        fn widened(
            &self,
            multiple: f32,
            revision: usize,
            requests: &mut Requests,
        ) -> Option<usize> {
            let grid = self.grid.as_ptr().addr();
            unsafe {
                widened(
                    grid,
                    self.store.as_ptr().addr(),
                    multiple,
                    revision,
                    requests,
                )
            }
            .map(|copy| copy.0[16])
        }
    }

    /// Only slots in use whose records are tree mesh maps in the trees'
    /// group grow, in a copy of the thread's own; the game's radii stay,
    /// and a multiple of 1 makes no copy.
    #[test]
    fn only_tree_mesh_maps_in_use_grow() {
        let map = Map::new();
        let mut requests = Requests::default();
        let column = map.widened(10.0, 0, &mut requests).unwrap();
        assert_eq!(column, requests.grown.as_ptr().addr());
        for slot in 0..16 {
            assert_eq!(
                requests.grown[slot / 8].0[slot % 8] > 41_516.45,
                matches!(slot, 0 | 5..=8),
                "slot {slot}"
            );
            assert_eq!(map.radii[slot / 8].0[slot % 8], 41_516.45);
        }
        assert!(map.widened(1.0, 0, &mut Requests::default()).is_none());
    }

    /// A change of multiple, a slot swapped in the bitmap at the same
    /// count and a map change counted each make the copy again, on every
    /// thread's copy.
    #[test]
    fn a_change_makes_the_copy_again() {
        let mut map = Map::new();
        let mut requests = Requests::default();
        map.widened(10.0, 0, &mut requests).unwrap();
        let far = requests.grown[0].0[5];
        map.widened(2.0, 0, &mut requests).unwrap();
        assert!(requests.grown[0].0[5] < far);
        map.widened(10.0, 0, &mut requests).unwrap();
        assert_eq!(requests.grown[0].0[5], far);
        map.used[0].set(map.used[0].get() ^ 0b1001);
        map.widened(10.0, 0, &mut requests).unwrap();
        assert_eq!(requests.grown[0].0[0], map.radii[0].0[0]);
        assert_eq!(requests.grown[0].0[3], far);
        let mut other = Requests::default();
        map.widened(10.0, 0, &mut other).unwrap();
        map.radii[0].0[3] = -1.0;
        map.radii[0].0[1] = 900.0;
        map.flags[5].set(0xA00);
        for requests in [&mut requests, &mut other] {
            map.widened(10.0, 1, requests).unwrap();
            assert_eq!(requests.grown[0].0[3], -1.0);
            assert_eq!(requests.grown[0].0[1], 900.0);
            assert_eq!(requests.grown[0].0[5], map.radii[0].0[5]);
        }
    }

    /// A grid read another way, or of another store, gets no copy.
    #[test]
    fn another_grid_gets_no_copy() {
        let mut map = Map::new();
        map.grid[4] = 1 << 32;
        assert!(map.widened(10.0, 0, &mut Requests::default()).is_none());
        map.grid[4] = 0;
        map.grid[1] = 0x1000;
        assert!(map.widened(10.0, 0, &mut Requests::default()).is_none());
    }
}
