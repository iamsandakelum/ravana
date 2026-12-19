//! Tests of the four replacements. Each runs against a plain model of the
//! game's function, written from its code, on thousands of random cases.
//! Where `RAVANA_GAME_DIR` names the game's folder, the game's own
//! function runs here too, from its executable's bytes, on the same cases
//! and must write what the model writes; the four starts and the spheres'
//! packing table are checked in the executable.

use std::sync::OnceLock;

use ravana_sys::vm::{self, Placement};
use ravana_title::hooks::{Function, TitleJobs};
use ravana_title::identity::KNOWN_BUILDS;

use super::{
    Feature, Replacement, buckets, dependants, keys, lacking, place, replacements, spheres,
};

/// The game's `find`, as the tests call it: its answer in the low byte.
type Find = unsafe extern "system" fn(usize, u32, usize) -> u8;

/// The game's `choose`, as the tests call it.
type Choose = unsafe extern "system" fn(usize, usize, u32, usize, u32, u32, usize) -> u32;

/// The game's `empty`, as the tests call it.
type Empty = unsafe extern "system" fn(usize) -> usize;

/// The game's `release`, as the tests call it.
type Release = unsafe extern "system" fn(usize, u32);

/// The bytes of the game's `find`, from its start to its `ret`.
const FIND_BYTES: usize = 0xA1;

/// The bytes of the game's `choose`.
const CHOOSE_BYTES: usize = 0x147;

/// The bytes of the game's `empty`.
const EMPTY_BYTES: usize = 0x82;

/// The bytes of the game's `release`.
const RELEASE_BYTES: usize = 0x14A;

/// The operands of the game's `choose` that name memory by its own
/// address: where each displacement lies in the function, where its
/// instruction ends, what it names, those bytes, and where the copy run
/// here keeps them. They are the step of the lanes' numbers, the packing
/// table and the lanes' first numbers.
const CHOOSE_NAMES: [(usize, usize, u32, usize, usize); 3] = [
    (0x47, 0x4B, 0x5F4_3840, 4, 0x1C0),
    (0x4E, 0x52, 0x65F_23A0, 0x2000, 0x200),
    (0x86, 0x8A, 0x5F4_3820, 32, 0x180),
];

/// The bytes of the copy of the game's `choose` run here, with what it
/// names.
const CHOOSE_COPY: usize = 0x2200;

/// What a place the code under test may write holds before it runs, to
/// see it left alone.
const UNTOUCHED: u32 = 0xA5A5_A5A5;

/// Repeatable random draws (xorshift).
struct Draws(u64);

impl Draws {
    /// The next draw.
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A draw below `bound`, 0 for a bound of 0.
    fn below(&mut self, bound: usize) -> usize {
        let bound = u64::try_from(bound.max(1)).unwrap();
        usize::try_from(self.next() % bound).unwrap()
    }

    /// A word.
    fn word(&mut self) -> u32 {
        u32::try_from(self.next() >> 32).unwrap()
    }

    /// Whether a draw of one in `odds` falls.
    fn one_in(&mut self, odds: usize) -> bool {
        self.below(odds) == 0
    }

    /// A float from `low` up to `high`.
    fn float(&mut self, low: f32, high: f32) -> f32 {
        let unit = f32::from_bits(0x3F80_0000 | (self.word() >> 9)) - 1.0;
        low + unit * (high - low)
    }
}

/// The `T` at `at`.
fn peek<T: Copy>(at: usize) -> T {
    unsafe { std::ptr::with_exposed_provenance::<T>(at).read_unaligned() }
}

/// Writes `value` at `at`.
fn poke<T>(at: usize, value: T) {
    unsafe { std::ptr::with_exposed_provenance_mut::<T>(at).write_unaligned(value) };
}

/// The address of the first of `items`, for the code under test.
fn address<T>(items: &mut [T]) -> usize {
    items.as_mut_ptr().expose_provenance()
}

/// The game's executable, read once; none without the game's folder.
fn game() -> Option<&'static [u8]> {
    static READ: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    READ.get_or_init(crate::tests::game_executable).as_deref()
}

/// Build 1.0.2.1's four functions.
fn jobs() -> TitleJobs {
    ravana_title::hooks::hooks(KNOWN_BUILDS[0].blake3)
        .unwrap()
        .title_jobs
}

/// `offset` from the image's base as a section table counts it.
fn rva(offset: usize) -> u32 {
    u32::try_from(offset).unwrap()
}

/// `bytes` on executable pages of their own: their address.
fn run_here(bytes: &[u8]) -> usize {
    let length = bytes.len().next_multiple_of(0x1000);
    let at = vm::allocate(None, length, 0x3000, 0x40, Placement::ANYWHERE).unwrap();
    let to = std::ptr::with_exposed_provenance_mut::<u8>(at);
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), to, bytes.len()) };
    at
}

/// The game's `function`, its first `length` bytes run here from its
/// executable: its address; none without the game's folder.
fn games(function: Function, length: usize) -> Option<usize> {
    let code = crate::tests::image_bytes(game()?, rva(function.offset), length)?;
    Some(run_here(&code))
}

/// The game's `choose`, run here from its executable with what its
/// operands name by its own address copied beside it and the operands
/// aimed at the copies: its address; none without the game's folder.
fn games_choose() -> Option<usize> {
    let game = game()?;
    let function = jobs().choose;
    let mut image = crate::tests::image_bytes(game, rva(function.offset), CHOOSE_BYTES)?;
    image.resize(CHOOSE_COPY, 0xCC);
    for (field, end, named, bytes, kept) in CHOOSE_NAMES {
        let displacement = i32::from_le_bytes(image[field..field + 4].try_into().unwrap());
        let aimed = (function.offset + end).checked_add_signed(displacement.try_into().unwrap());
        assert_eq!(aimed, Some(named as usize));
        let copy = crate::tests::image_bytes(game, named, bytes)?;
        image[kept..kept + bytes].copy_from_slice(&copy);
        let moved = i32::try_from(kept).unwrap() - i32::try_from(end).unwrap();
        image[field..field + 4].copy_from_slice(&moved.to_le_bytes());
    }
    Some(run_here(&image))
}

/// Where `RAVANA_GAME_DIR` names the game's folder, each of the four
/// functions starts in its executable with the bytes its replacement's
/// jump covers.
#[test]
fn the_games_executable_holds_each_start() {
    let Some(game) = game() else {
        return;
    };
    for (name, function) in jobs().functions() {
        let found = crate::tests::image_bytes(game, rva(function.offset), function.start.len());
        assert_eq!(found.as_deref(), Some(function.start), "{name}");
    }
}

/// The first feature a replacement needs that the processor lacks is the
/// one named, and none is named where it lacks none.
#[test]
fn a_replacement_lacking_a_feature_names_it() {
    let all = [Feature::Avx2, Feature::Fma, Feature::Popcnt];
    assert_eq!(lacking(&all, |_| true), None);
    assert_eq!(
        lacking(&all, |feature| feature != Feature::Fma),
        Some(Feature::Fma)
    );
    assert_eq!(lacking(&all, |_| false), Some(Feature::Avx2));
    assert_eq!(lacking(&[], |_| false), None);
    assert_eq!(Feature::Popcnt.name(), "POPCNT");
}

/// The four replacements stand for the build's four functions in their
/// order, the lookup needing nothing, the spheres' choice AVX2, FMA and
/// POPCNT, and the other two AVX2.
#[test]
fn the_replacements_stand_for_the_builds_four() {
    let jobs = jobs();
    let made = replacements(&jobs);
    for ((name, function), replacement) in jobs.functions().into_iter().zip(made) {
        assert_eq!((replacement.name, replacement.function), (name, function));
        assert_ne!(replacement.with, 0);
    }
    assert_eq!(made[0].needs, &[]);
    assert_eq!(
        made[1].needs,
        &[Feature::Avx2, Feature::Fma, Feature::Popcnt]
    );
    assert_eq!(made[2].needs, &[Feature::Avx2]);
    assert_eq!(made[3].needs, &[Feature::Avx2]);
}

/// A start of the known bytes, on a page of the test's, runs Ravana's
/// function once placed: here the lookup's, which finds a key's place in a
/// run. A start of other bytes is refused and left as it was.
#[test]
fn a_placed_start_runs_ravanas_function() {
    let start = jobs().find.start;
    let mut code = start.to_vec();
    code.extend_from_slice(&[0x5E, 0xC3]);
    let replacement = Replacement {
        name: "key lookup",
        function: Function {
            offset: 0,
            start,
            moved: &[],
        },
        with: keys::find as *const () as usize,
        needs: &[],
    };
    let page = run_here(&code);
    place(page, &replacement).unwrap();
    let index = Index {
        entries: 0,
        capacity: 0,
        pairs: Vec::new(),
        run: 9,
        item_key: 0,
    };
    let laid = Laid::new(&index);
    let find = unsafe { std::mem::transmute::<usize, Find>(page) };
    let mut found = [UNTOUCHED];
    assert_eq!(unsafe { find(laid.at(), 4, address(&mut found)) }, 1);
    assert_eq!(found, [4]);
    let mut other = code.clone();
    other[3] = 0x18;
    let page = run_here(&other);
    assert!(place(page, &replacement).is_err());
    assert_eq!(peek::<[u8; 7]>(page).as_slice(), other.as_slice());
}

/// An index as the game's code reads one.
#[derive(Debug, Clone)]
struct Index {
    /// Its entries; none makes it a run of numbers.
    entries: u32,
    /// The pairs of its table, a power of two or none.
    capacity: u32,
    /// Its table's pairs, a key and a place each.
    pairs: Vec<[u32; 2]>,
    /// Its run's length.
    run: u16,
    /// Its item's key.
    item_key: u32,
}

/// The key of an empty pair.
const EMPTY_KEY: u32 = u32::MAX;

/// An index laid out as the game's in memory of the test's: its header,
/// its pairs and its item.
struct Laid {
    /// The header, 0x70 bytes.
    header: Vec<u64>,
    /// The pairs, kept for the header's address of them.
    _pairs: Vec<[u32; 2]>,
    /// The item, its key at +0x1C, kept for the header's address of it.
    _item: Vec<u32>,
}

impl Laid {
    /// `index` laid out: its table's count of pairs at +0x18, its entries
    /// at +0x1C, its pairs' address at +0x20, its item's at +0x28 and its
    /// run's length at +0x6C.
    fn new(index: &Index) -> Self {
        let mut header = vec![0_u64; 14];
        let mut pairs = index.pairs.clone();
        let mut item = vec![0_u32; 8];
        item[7] = index.item_key;
        let at = address(&mut header);
        poke(at + 0x18, index.capacity);
        poke(at + 0x1C, index.entries);
        poke(at + 0x20, address(&mut pairs));
        poke(at + 0x28, address(&mut item));
        poke(at + 0x6C, index.run);
        Self {
            header,
            _pairs: pairs,
            _item: item,
        }
    }

    /// The header's address.
    fn at(&self) -> usize {
        self.header.as_ptr().expose_provenance()
    }
}

/// The game's `find`, written plainly from its code. With no entries, a
/// run of one finds the key 0 and its item's key at 0, and any other run
/// a key below its length at itself. With entries, a key not all ones is
/// looked for in a table of pairs from the pair its low bits name, one on
/// at a time, until it or an empty pair.
fn find_modelled(index: &Index, key: u32) -> Option<u32> {
    if index.entries == 0 {
        let run = u32::from(index.run);
        if run == 1 {
            return (key == 0 || key == index.item_key).then_some(0);
        }
        return (key < run).then_some(key);
    }
    if key == EMPTY_KEY || index.capacity == 0 {
        return None;
    }
    let mask = index.capacity - 1;
    let mut at = key & mask;
    loop {
        let [held, place] = index.pairs[at as usize];
        if held == key {
            return Some(place);
        }
        if held == EMPTY_KEY {
            return None;
        }
        at = (at + 1) & mask;
    }
}

/// A random run of numbers and the keys to look up in it: around its
/// length, its item's key, any word and all ones.
fn random_run(draws: &mut Draws) -> (Index, Vec<u32>) {
    let run = match draws.below(5) {
        0 => 0,
        1 | 2 => 1,
        3 => 2 + draws.below(8),
        _ => draws.below(0x1_0000),
    };
    let item_key = if draws.one_in(2) {
        draws.word()
    } else {
        u32::try_from(draws.below(4)).unwrap()
    };
    let index = Index {
        entries: 0,
        capacity: draws.word(),
        pairs: Vec::new(),
        run: u16::try_from(run).unwrap(),
        item_key,
    };
    let run = u32::try_from(run).unwrap();
    let keys = vec![
        0,
        1,
        2,
        run.wrapping_sub(1),
        run,
        run + 1,
        item_key,
        draws.word(),
        u32::try_from(draws.below(70_000)).unwrap(),
        EMPTY_KEY,
    ];
    (index, keys)
}

/// A random table of a power of two of pairs up to 256, or none, filled
/// short of full by probing as the game's does, many of its keys sharing
/// their low bits; and the keys to look up in it: each held, others
/// sharing those bits, any word and all ones.
fn random_table(draws: &mut Draws) -> (Index, Vec<u32>) {
    let capacity = if draws.one_in(20) {
        0
    } else {
        1_u32 << draws.below(9)
    };
    let mask = capacity.max(1) - 1;
    let shared = draws.word() & mask;
    let alike = |draws: &mut Draws| (draws.word() & !mask) | shared;
    let mut pairs = vec![[EMPTY_KEY, 0]; capacity as usize];
    let mut held = Vec::new();
    for _ in 0..draws.below(capacity as usize) {
        let key = loop {
            let key = if draws.one_in(2) {
                alike(draws)
            } else {
                draws.word()
            };
            if key != EMPTY_KEY && !held.contains(&key) {
                break key;
            }
        };
        let mut at = key & mask;
        while pairs[at as usize][0] != EMPTY_KEY {
            at = (at + 1) & mask;
        }
        pairs[at as usize] = [key, draws.word()];
        held.push(key);
    }
    let mut keys = held;
    keys.extend([alike(draws), alike(draws), draws.word(), EMPTY_KEY]);
    let index = Index {
        entries: 1 + u32::try_from(draws.below(1000)).unwrap(),
        capacity,
        pairs,
        run: u16::try_from(draws.below(0x1_0000)).unwrap(),
        item_key: draws.word(),
    };
    (index, keys)
}

/// On thousands of random indexes, runs of numbers and tables of every
/// size up to 256 pairs, Ravana's `find` finds what the model finds and
/// writes nothing for a key not found; where the game's folder is given,
/// the game's own `find`, run here, finds the same.
#[test]
fn find_finds_what_the_game_finds() {
    let games =
        games(jobs().find, FIND_BYTES).map(|at| unsafe { std::mem::transmute::<usize, Find>(at) });
    let mut draws = Draws(0x2545_F491_4F6C_DD1D);
    for case in 0..4000 {
        let (index, keys) = if case % 3 == 0 {
            random_run(&mut draws)
        } else {
            random_table(&mut draws)
        };
        let laid = Laid::new(&index);
        for key in keys {
            let want = find_modelled(&index, key);
            let wanted = (want.is_some(), want.unwrap_or(UNTOUCHED));
            let mut found = [UNTOUCHED];
            let answer = unsafe { keys::find(laid.at(), key, address(&mut found)) };
            assert_eq!(answer, u32::from(want.is_some()), "{index:?} {key:#x}");
            assert_eq!(found[0], wanted.1, "{index:?} {key:#x}");
            if let Some(game) = games {
                let mut found = [UNTOUCHED];
                let answer = unsafe { game(laid.at(), key, address(&mut found)) };
                assert_eq!((answer != 0, found[0]), wanted, "{index:?} {key:#x}");
            }
        }
    }
}

/// Eight floats on 32 bytes, as the game's arrays of spheres keep a block.
#[derive(Debug, Clone, Copy)]
#[repr(align(32))]
struct Eight([f32; 8]);

/// A record of spheres as the game's code reads one: its count, and its
/// centres' x, y and z and squared radii, in blocks of eight.
#[derive(Debug, Clone)]
struct Record {
    /// The spheres counted.
    count: i32,
    /// The centres' x, y and z and the squared radii.
    arrays: [Vec<Eight>; 4],
}

/// A record laid out as the game's in memory of the test's: its count,
/// then its arrays' addresses, and the arrays.
struct LaidRecord {
    /// The count and the addresses.
    header: Vec<u64>,
    /// The arrays, kept for the header's addresses of them.
    _arrays: [Vec<Eight>; 4],
}

impl LaidRecord {
    /// `record` laid out.
    fn new(record: &Record) -> Self {
        let mut header = vec![0_u64; 5];
        let mut arrays = record.arrays.clone();
        let at = address(&mut header);
        poke(at, record.count);
        for (place, array) in arrays.iter_mut().enumerate() {
            poke(at + 8 + 8 * place, address(array));
        }
        Self {
            header,
            _arrays: arrays,
        }
    }

    /// The header's address.
    fn at(&self) -> usize {
        self.header.as_ptr().expose_provenance()
    }
}

/// The squared distance of `centre` from `point`: `dx * dx` rounded, then
/// `dy * dy` and `dz * dz` each added with one rounding.
fn squared_distance(centre: [f32; 3], point: [f32; 3]) -> f32 {
    let [dx, dy, dz] = [0, 1, 2].map(|axis| centre[axis] - point[axis]);
    dz.mul_add(dz, dy.mul_add(dy, dx * dx))
}

/// The game's `choose`, written plainly from its code. In each block from
/// `first` to `end`, eight places from the count take the spheres chosen,
/// in their lanes' order, then zeros; a sphere is chosen where its number,
/// eight a block and one a lane, is below the record's count as signed
/// words and its squared distance from `point` at most its squared
/// radius, and the count goes up by those chosen. The count.
fn choose_modelled(
    record: &Record,
    point: [f32; 3],
    (first, end): (u32, u32),
    mut count: u32,
    (numbers, distances): (&mut [u32], &mut [u32]),
) -> u32 {
    for block in first..end {
        let mut places = [[0_u32; 2]; 8];
        let mut chosen = 0;
        for lane in 0..8 {
            let [x, y, z, radius] =
                [0, 1, 2, 3].map(|array| record.arrays[array][block as usize].0[lane]);
            let number = block
                .wrapping_mul(8)
                .wrapping_add(u32::try_from(lane).unwrap());
            let squared = squared_distance([x, y, z], point);
            if number.cast_signed() < record.count && squared <= radius {
                places[chosen] = [number, squared.to_bits()];
                chosen += 1;
            }
        }
        for (place, [number, distance]) in places.into_iter().enumerate() {
            numbers[count as usize + place] = number;
            distances[count as usize + place] = distance;
        }
        count += u32::try_from(chosen).unwrap();
    }
    count
}

/// A random call of `choose`: a record of one to six blocks around a point,
/// spheres near it, some with a squared radius exactly their squared
/// distance, some not a number or infinite; a count of the record's
/// spheres, of fewer or of more, or a far signed word; a range of no
/// block, one, two or more; and a count already written.
fn random_choice(draws: &mut Draws) -> (Record, [f32; 3], (u32, u32), u32) {
    let blocks = 1 + draws.below(6);
    let point = [0; 3].map(|_| draws.float(-8.0, 8.0));
    let mut arrays = [0; 4].map(|_| vec![Eight([0.0; 8]); blocks]);
    for block in 0..blocks {
        for lane in 0..8 {
            let centre = point.map(|axis| axis + draws.float(-6.0, 6.0));
            let mut radius = match draws.below(12) {
                0 => squared_distance(centre, point),
                1 => f32::INFINITY,
                2 => f32::NAN,
                _ => draws.float(0.0, 40.0),
            };
            if draws.one_in(40) {
                radius = -0.0;
            }
            for (axis, value) in centre.into_iter().enumerate() {
                arrays[axis][block].0[lane] = if draws.one_in(60) { f32::NAN } else { value };
            }
            arrays[3][block].0[lane] = radius;
        }
    }
    let spheres = i32::try_from(blocks * 8).unwrap();
    let count = match draws.below(8) {
        0 => i32::MIN,
        1 => -i32::try_from(draws.below(9)).unwrap(),
        2 => i32::MAX,
        3 => spheres,
        _ => i32::try_from(draws.below(blocks * 8 + 6)).unwrap(),
    };
    let first = draws.below(blocks + 1);
    let end = match draws.below(5) {
        0 => first.saturating_sub(draws.below(2)),
        1 => (first + 1).min(blocks),
        2 => (first + 2).min(blocks),
        _ => first + draws.below(blocks - first + 1),
    };
    let range = (u32::try_from(first).unwrap(), u32::try_from(end).unwrap());
    let written = u32::try_from(draws.below(40)).unwrap();
    (Record { count, arrays }, point, range, written)
}

/// On thousands of random calls, ranges of no block, one, two and more,
/// spheres of every count with radii not a number and infinite among them,
/// Ravana's `choose` gives the model's count and its places below it, and
/// every place it writes past them holds what the model writes there;
/// where the game's folder is given, the game's own `choose`, run here,
/// gives the count and writes every place as the model does.
#[test]
fn choose_chooses_what_the_game_chooses() {
    let games = games_choose().map(|at| unsafe { std::mem::transmute::<usize, Choose>(at) });
    let mut draws = Draws(0x9E37_79B9_7F4A_7C15);
    for _ in 0..6000 {
        let (record, point, range, written) = random_choice(&mut draws);
        let places = written as usize + 8 * record.arrays[0].len() + 8;
        let mut want = (vec![UNTOUCHED; places], vec![UNTOUCHED; places]);
        let count = choose_modelled(
            &record,
            point,
            range,
            written,
            (want.0.as_mut_slice(), want.1.as_mut_slice()),
        );
        let laid = LaidRecord::new(&record);
        let mut at = [point[0], point[1], point[2], 0.0];
        let mut ours = (vec![UNTOUCHED; places], vec![UNTOUCHED; places]);
        let (numbers, distances) = (address(&mut ours.0), address(&mut ours.1));
        let got = unsafe {
            spheres::choose(
                numbers,
                distances,
                written,
                laid.at(),
                range.0,
                range.1,
                address(&mut at),
            )
        };
        assert_eq!(got, count, "{record:?} {point:?} {range:?} {written}");
        for place in 0..places {
            for (mine, model) in [
                (ours.0[place], want.0[place]),
                (ours.1[place], want.1[place]),
            ] {
                if place < count as usize {
                    assert_eq!(mine, model, "place {place} of {record:?} {range:?}");
                } else {
                    assert!(
                        mine == UNTOUCHED || mine == model,
                        "place {place} of {record:?} {range:?}"
                    );
                }
            }
        }
        if let Some(game) = games {
            let mut theirs = (vec![UNTOUCHED; places], vec![UNTOUCHED; places]);
            let (numbers, distances) = (address(&mut theirs.0), address(&mut theirs.1));
            let got = unsafe {
                game(
                    numbers,
                    distances,
                    written,
                    laid.at(),
                    range.0,
                    range.1,
                    address(&mut at),
                )
            };
            assert_eq!(
                (got, theirs),
                (count, want),
                "{record:?} {point:?} {range:?}"
            );
        }
    }
}

/// Where the game's folder is given, the game's table that orders a
/// block's places holds, for each mask of its eight lanes, the lanes the
/// mask sets in order, then its lowest clear lane in every place left, as
/// Ravana's order does.
#[test]
fn the_games_packing_table_orders_as_ours() {
    let Some(game) = game() else {
        return;
    };
    let (_, _, named, bytes, _) = CHOOSE_NAMES[1];
    let table = crate::tests::image_bytes(game, named, bytes).unwrap();
    for (mask, row) in table.as_chunks::<32>().0.iter().enumerate() {
        let set: Vec<u32> = (0_u32..8).filter(|lane| (mask >> lane) & 1 == 1).collect();
        let clear = (0_u32..8).find(|lane| (mask >> lane) & 1 == 0).unwrap_or(0);
        let mut want = set;
        want.resize(8, clear);
        let found: Vec<u32> = row
            .as_chunks::<4>()
            .0
            .iter()
            .map(|word| u32::from_le_bytes(*word))
            .collect();
        assert_eq!(found, want, "mask {mask:#04x}");
    }
}

/// Where an owner keeps its table's address.
const OWNER_TABLE_AT: usize = 0xF_0010;

/// Where an owner keeps the word emptying sets.
const OWNER_MARK_AT: usize = 0xF_001C;

/// The words of an owner the tests lay out, through its mark.
const OWNER_WORDS: usize = 0xF_0020 / 8;

/// The words of a table: its buckets' address, their count, its nodes'
/// count, two more, and its free list's head.
const TABLE_WORDS: usize = 6;

/// The words of a node: its free list's link first, its chain's fifth.
const NODE_WORDS: usize = 6;

/// An owner, its bucket table, the table's buckets and its nodes, in
/// memory of the test's laid out as the game's.
struct Emptying {
    /// The owner, its table's address at +0xF0010 and its word at
    /// +0xF001C.
    owner: Vec<u64>,
    /// The table.
    table: Vec<u64>,
    /// The buckets.
    buckets: Vec<u64>,
    /// The nodes.
    nodes: Vec<[u64; NODE_WORDS]>,
}

impl Emptying {
    /// The words emptying may change and those around them: the owner's
    /// last four, the table's, the buckets' and the nodes'.
    fn words(&self) -> Vec<u64> {
        let mut words = self.owner[OWNER_WORDS - 4..].to_vec();
        words.extend(&self.table);
        words.extend(&self.buckets);
        words.extend(self.nodes.iter().flatten());
        words
    }

    /// Puts back the words [`Emptying::words`] gave.
    fn put_back(&mut self, words: &[u64]) {
        let (owner, rest) = words.split_at(4);
        let (table, rest) = rest.split_at(TABLE_WORDS);
        let (buckets, nodes) = rest.split_at(self.buckets.len());
        self.owner[OWNER_WORDS - 4..].copy_from_slice(owner);
        self.table.copy_from_slice(table);
        self.buckets.copy_from_slice(buckets);
        for (node, words) in self.nodes.iter_mut().zip(nodes.as_chunks::<NODE_WORDS>().0) {
            *node = *words;
        }
    }
}

/// The counts of buckets the random tables take.
const BUCKET_COUNTS: [usize; 14] = [0, 1, 2, 7, 15, 16, 17, 31, 32, 33, 47, 64, 100, 257];

/// A random owner laid out in `owner`'s words: a table of no bucket to 257,
/// its nodes, up to 400, chained into all its buckets or a few, its count
/// of them right, short, long or none, and random words wherever emptying
/// should not write.
fn random_owner(draws: &mut Draws, mut owner: Vec<u64>) -> Emptying {
    let count = BUCKET_COUNTS[draws.below(BUCKET_COUNTS.len())];
    let nodes = if count == 0 {
        0
    } else {
        draws.below((3 * count + 4).min(400))
    };
    let mut buckets = vec![0_u64; count];
    let mut made = vec![[0_u64; NODE_WORDS]; nodes];
    for node in &mut made {
        node.fill_with(|| draws.next());
    }
    let first = address(&mut made);
    let used = 1 + draws.below(count);
    for (number, node) in made.iter_mut().enumerate() {
        let bucket = if draws.one_in(2) {
            draws.below(used)
        } else {
            draws.below(count)
        };
        node[4] = buckets[bucket];
        buckets[bucket] = u64::try_from(first + number * NODE_WORDS * 8).unwrap();
    }
    let counted = match draws.below(6) {
        0 => nodes.saturating_sub(1 + draws.below(4)),
        1 => nodes + 1 + draws.below(4),
        2 => 0,
        _ => nodes,
    };
    let mut table = vec![0_u64; TABLE_WORDS];
    table.fill_with(|| draws.next());
    table[0] = u64::try_from(address(&mut buckets)).unwrap();
    table[1] = (u64::from(draws.word()) << 32) | u64::try_from(count).unwrap();
    table[2] = (u64::from(draws.word()) << 32) | u64::try_from(counted).unwrap();
    owner[OWNER_WORDS - 4..].fill_with(|| draws.next());
    owner[OWNER_TABLE_AT / 8] = u64::try_from(address(&mut table)).unwrap();
    Emptying {
        owner,
        table,
        buckets,
        nodes: made,
    }
}

/// The game's `empty`, written plainly from its code on the owner at
/// `owner`. Bucket after bucket from the first, each chain goes node by
/// node on the free list's head, the table's head written each time, and
/// the bucket is written null whether it held a chain or not, until the
/// buckets end or, after a bucket, no nodes are left to go; then the
/// table counts none and the owner's word takes 0x3000. The table's
/// address.
fn empty_modelled(owner: usize) -> usize {
    let table = peek::<usize>(owner + OWNER_TABLE_AT);
    let count = peek::<u32>(table + 8) as usize;
    let mut left = peek::<u32>(table + 0x10);
    if count != 0 && left != 0 {
        let mut bucket = 0;
        loop {
            let at = peek::<usize>(table) + bucket * 8;
            let mut node = peek::<usize>(at);
            while node != 0 {
                let next = peek::<usize>(node + 0x20);
                poke(node, peek::<usize>(table + 0x28));
                poke(table + 0x28, node);
                left = left.wrapping_sub(1);
                node = next;
            }
            poke(at, 0_usize);
            bucket += 1;
            if bucket >= count || left == 0 {
                break;
            }
        }
    }
    poke(table + 0x10, 0_u32);
    poke(owner + OWNER_MARK_AT, 0x3000_u32);
    table
}

/// On thousands of random tables, of no bucket to 257, crowded and sparse,
/// counting their nodes right, short, long or not at all, Ravana's
/// `empty` leaves the owner, the table, the buckets and the nodes word
/// for word as the model does and gives the table; where the game's
/// folder is given, so does the game's own, run here.
#[test]
fn empty_leaves_what_the_game_leaves() {
    let games = games(jobs().empty, EMPTY_BYTES)
        .map(|at| unsafe { std::mem::transmute::<usize, Empty>(at) });
    let mut draws = Draws(0xD1B5_4A32_D192_ED03);
    let mut owner = vec![0_u64; OWNER_WORDS];
    for _ in 0..2000 {
        let mut laid = random_owner(&mut draws, owner);
        let at = address(&mut laid.owner);
        let before = laid.words();
        let table = empty_modelled(at);
        let want = laid.words();
        laid.put_back(&before);
        assert_eq!(unsafe { buckets::empty(at) }, table);
        assert!(laid.words() == want, "the words differ from the model's");
        if let Some(game) = games {
            laid.put_back(&before);
            assert_eq!(unsafe { game(at) }, table);
            assert!(
                laid.words() == want,
                "the game's words differ from the model's"
            );
        }
        owner = laid.owner;
    }
}

/// 32 bytes on 32, as the tests lay out a graph and its rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(align(32))]
struct Line([u8; 32]);

/// The bytes of a graph the tests lay out, through its rows' address.
const GRAPH_BYTES: usize = 0x1AA8;

/// Where a graph's first plane starts.
const PLANES_AT: usize = 0x310;

/// The bytes of a plane and of a row, a bit for each job.
const PLANE_BYTES: usize = 0x220;

/// Where a graph keeps its rows' address.
const ROWS_AT: usize = 0x1AA0;

/// Where a graph keeps the byte a release sets.
const RELEASED_AT: usize = 0x1850;

/// The bytes of `lines`.
fn bytes_of(lines: &[Line]) -> Vec<u8> {
    lines.iter().flat_map(|line| line.0).collect()
}

/// Puts `bytes` back into `lines`.
fn put_lines(lines: &mut [Line], bytes: &[u8]) {
    for (line, bytes) in lines.iter_mut().zip(bytes.as_chunks::<32>().0) {
        line.0 = *bytes;
    }
}

/// The game's `release`, written plainly from its code on a graph's bytes
/// `graph`: each job's count, its seven bits across the first seven
/// planes, the lowest first, lowered by one modulo 128 where `row` marks
/// the job; each job's bit of the eighth plane set where its count is
/// then not 0, clear where it is; and the byte at +0x1850 set.
fn release_modelled(graph: &mut [u8], row: &[u8]) {
    for job in 0..PLANE_BYTES * 8 {
        let (byte, bit) = (job / 8, job % 8);
        let mut count = 0_u8;
        for plane in 0..7 {
            count |= ((graph[PLANES_AT + plane * PLANE_BYTES + byte] >> bit) & 1) << plane;
        }
        if (row[byte] >> bit) & 1 == 1 {
            count = count.wrapping_sub(1) & 0x7F;
        }
        for plane in 0..8 {
            let set = if plane < 7 {
                (count >> plane) & 1 == 1
            } else {
                count != 0
            };
            let at = PLANES_AT + plane * PLANE_BYTES + byte;
            graph[at] = (graph[at] & !(1 << bit)) | (u8::from(set) << bit);
        }
    }
    graph[RELEASED_AT] = 1;
}

/// A random row's bytes: random, full, empty or of a bit here and there.
fn random_row(draws: &mut Draws) -> Vec<u8> {
    let style = draws.below(4);
    (0..PLANE_BYTES)
        .map(|_| match style {
            0 => 0xFF,
            2 if draws.one_in(16) => 1 << draws.below(8),
            1 | 2 => 0,
            _ => draws.word().to_le_bytes()[0],
        })
        .collect()
}

/// On hundreds of random releases, with the planes starting on 32 bytes
/// and 16 past, rows on 32 and 16 past, rows dense, sparse, full and
/// empty, and the job's register holding more than its 16 bits, Ravana's
/// `release` leaves the graph byte for byte as the model does and the
/// rows as they were; where the game's folder is given, so does the
/// game's own, run here.
#[test]
fn release_leaves_what_the_game_leaves() {
    let games = games(jobs().release, RELEASE_BYTES)
        .map(|at| unsafe { std::mem::transmute::<usize, Release>(at) });
    let mut draws = Draws(0x6A09_E667_F3BC_C909);
    for case in 0..800 {
        let shift = 16 * (case % 2);
        let rows_shift = 16 * draws.below(2);
        let jobs = 1 + draws.below(12);
        let mut graph = vec![Line([0; 32]); GRAPH_BYTES / 32 + 2];
        let mut rows = vec![Line([0; 32]); jobs * PLANE_BYTES / 32 + 2];
        for line in &mut graph {
            line.0.fill_with(|| draws.word().to_le_bytes()[0]);
        }
        let mut row_bytes = bytes_of(&rows);
        for job in 0..jobs {
            let at = rows_shift + job * PLANE_BYTES;
            row_bytes[at..at + PLANE_BYTES].copy_from_slice(&random_row(&mut draws));
        }
        put_lines(&mut rows, &row_bytes);
        let graph_at = address(&mut graph) + shift;
        poke(graph_at + ROWS_AT, address(&mut rows) + rows_shift);
        let job = draws.below(jobs);
        let argument = u32::try_from(job).unwrap() | (draws.word() << 16);
        let before = bytes_of(&graph);
        let mut want = before.clone();
        let row = rows_shift + job * PLANE_BYTES;
        release_modelled(
            &mut want[shift..shift + GRAPH_BYTES],
            &row_bytes[row..row + PLANE_BYTES],
        );
        unsafe { dependants::release(graph_at, argument) };
        assert!(
            bytes_of(&graph) == want,
            "case {case}: the graph differs from the model's"
        );
        assert!(
            bytes_of(&rows) == row_bytes,
            "case {case}: the rows changed"
        );
        if let Some(game) = games {
            put_lines(&mut graph, &before);
            unsafe { game(graph_at, argument) };
            assert!(
                bytes_of(&graph) == want,
                "case {case}: the game's graph differs from the model's"
            );
        }
    }
}
