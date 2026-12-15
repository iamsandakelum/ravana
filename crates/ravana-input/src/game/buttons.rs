//! Which of the pad's buttons the game reads each of its inputs on now:
//! the live mappings of the inputs it has on, those of each input's own
//! and those its table of sources lists under the pad's buttons and
//! sticks, and of each such mapping the sources it reads as a button
//! alone, not held with another. Keys follow the game's layout by them.

use ravana_sys::probe;
use ravana_title::sites::{
    INPUT_ENABLED, INPUT_FLAGS_AT, INPUT_HASH_AT, INPUT_MAPPING_COUNT_AT, INPUT_MAPPINGS_AT,
    INPUT_VALUE_SIZE, MAPPING_INPUT_AT, MAPPING_LIVE_AT, MAPPING_SOURCES_AT, NO_SECOND_SOURCE,
    PAD_BUTTON_SOURCES, SOURCE_ENTRY_SIZE, STICK_SOURCES,
};

use super::{Live, address, pointer};

/// The most mappings of its own an input is read for.
const MOST_OWN: usize = 16;

/// The most sources a mapping is read for.
const MOST_SOURCES: usize = 32;

/// How many button sources the pad has.
const BUTTONS: u32 = 16;

/// Whether `source` is one of the pad's buttons or sticks.
fn pad_source(source: u32) -> bool {
    (PAD_BUTTON_SOURCES..PAD_BUTTON_SOURCES + BUTTONS).contains(&source)
        || STICK_SOURCES.contains(&source)
}

impl Live {
    /// The buttons the live mapping at `mapping` reads alone, a bit each
    /// from [`PAD_BUTTON_SOURCES`]: none while it is not live, or when it
    /// is of a kind that keeps no sources where these are read; `None`
    /// when it cannot be read.
    fn buttons_read(&self, mapping: usize) -> Option<u16> {
        if probe::read_u8(mapping + MAPPING_LIVE_AT)? != 1 {
            return Some(0);
        }
        let class = usize::try_from(probe::read_u64(mapping)?)
            .ok()?
            .wrapping_sub(self.base);
        if !self.sites.mapping_classes.contains(&class) {
            return Some(0);
        }
        let set = probe::read_u64(mapping + MAPPING_SOURCES_AT)?;
        if !pointer(set, 4) {
            return Some(0);
        }
        let set = address(set)?;
        let room = probe::read_u32(set)?;
        let count = probe::read_u32(set + 4)?;
        let entries = probe::read_u64(set + 8)?;
        let most = u32::try_from(MOST_SOURCES).ok()?;
        if count == 0 || count > most || count > room || !pointer(entries, 4) {
            return Some(0);
        }
        let entries = address(entries)?;
        let mut buttons = 0_u16;
        for entry in 0..usize::try_from(count).ok()? {
            let at = entries + entry * SOURCE_ENTRY_SIZE;
            let source = probe::read_u32(at)?;
            let button = source.wrapping_sub(PAD_BUTTON_SOURCES);
            if button < BUTTONS && probe::read_u32(at + 4)? == NO_SECOND_SOURCE {
                buttons |= 1 << button;
            }
        }
        Some(buttons)
    }

    /// The buttons the game reads each input of `hashes` on now, a bit
    /// each from [`PAD_BUTTON_SOURCES`], through the live mappings of the
    /// inputs it has on, by the hashes of their names: none for an input
    /// it has off, does not have, or reads on no button alone; `None` when
    /// its tables cannot be read.
    pub(crate) fn buttons_of(&self, hashes: &[u32]) -> Option<Vec<u16>> {
        let mut buttons = vec![0_u16; hashes.len()];
        for (which, mapping) in self.mappings_of(hashes, true)? {
            buttons[which] |= self.buttons_read(mapping)?;
        }
        Some(buttons)
    }

    /// Whether the game reads each input of `hashes` now, by the hashes of
    /// their names: it has the input on and a mapping of it is live, on a
    /// button, a trigger or a stick; `None` when its tables cannot be read.
    pub(crate) fn live_of(&self, hashes: &[u32]) -> Option<Vec<bool>> {
        let mut live = vec![false; hashes.len()];
        for (which, mapping) in self.mappings_of(hashes, true)? {
            live[which] |= probe::read_u8(mapping + MAPPING_LIVE_AT)? == 1;
        }
        Some(live)
    }

    /// The mappings of the inputs of `hashes`, those the game has on alone
    /// when `on`, by the hashes of their names, each with the place of its
    /// input among `hashes`: an input's own and those its table of sources
    /// lists under the pad's buttons and sticks, live or not; `None` when
    /// its tables cannot be read.
    pub(super) fn mappings_of(&self, hashes: &[u32], on: bool) -> Option<Vec<(usize, usize)>> {
        let (values, count) = self.inputs()?;
        let mut numbers: Vec<Option<usize>> = vec![None; hashes.len()];
        for input in 0..count {
            let value = values + input * INPUT_VALUE_SIZE;
            let hash = probe::read_u32(value + INPUT_HASH_AT)?;
            if let Some(at) = hashes.iter().position(|known| *known == hash)
                && (!on || probe::read_u8(value + INPUT_FLAGS_AT)? & INPUT_ENABLED != 0)
            {
                numbers[at] = Some(input);
            }
        }
        let mut mappings: Vec<(usize, usize)> = Vec::new();
        let mut keep = |which: usize, mapping: usize| {
            if !mappings.contains(&(which, mapping)) {
                mappings.push((which, mapping));
            }
        };
        for (which, number) in numbers.iter().enumerate() {
            let Some(number) = *number else {
                continue;
            };
            let value = values + number * INPUT_VALUE_SIZE;
            let own = usize::try_from(probe::read_u32(value + INPUT_MAPPING_COUNT_AT)?).ok()?;
            let list = probe::read_u64(value + INPUT_MAPPINGS_AT)?;
            if own == 0 || own > MOST_OWN || !pointer(list, 8) {
                continue;
            }
            let list = address(list)?;
            for index in 0..own {
                let mapping = probe::read_u64(list + index * 8)?;
                if pointer(mapping, 8) {
                    keep(which, address(mapping)?);
                }
            }
        }
        self.each_listed(pad_source, |mapping| {
            let input = usize::from(probe::read_u16(mapping + MAPPING_INPUT_AT)?);
            if let Some(which) = numbers.iter().position(|number| *number == Some(input)) {
                keep(which, mapping);
            }
            Some(())
        })?;
        Some(mappings)
    }
}

#[cfg(test)]
mod tests {
    use crate::game::Live;
    use ravana_title::sites::{
        INPUT_ENABLED, INPUT_FLAGS_AT, INPUT_HASH_AT, INPUT_MAPPING_COUNT_AT, INPUT_MAPPINGS_AT,
        INPUT_VALUE_SIZE, InputSites, MAPPING_INPUT_AT, MAPPING_LIVE_AT, MAPPING_SOURCES_AT,
        NO_SECOND_SOURCE, SOURCE_RECORDS_AT,
    };

    /// Where the made-up game keeps its input values.
    const VALUES: usize = 0x1000;

    /// Where it keeps its one group of sources.
    const GROUPS: usize = 0x3000;

    /// Where it keeps its lists of mappings, 0x20 bytes each.
    const LISTS: usize = 0x5000;

    /// Where it keeps its mappings, 0x60 bytes each.
    const MAPPINGS: usize = 0x6000;

    /// Where it keeps the mappings' sources: 0x80 bytes each, the set's
    /// head and then its entries.
    const SETS: usize = 0x7000;

    /// The made-up game's inputs 1 to 3, by the hashes of their names.
    const HASHES: [u32; 4] = [0, 0x1111_1111, 0x2222_2222, 0x3333_3333];

    /// Writes `bytes` at byte `at` of `memory`.
    fn put(memory: &mut [u64], at: usize, bytes: &[u8]) {
        for (offset, byte) in bytes.iter().enumerate() {
            let word = &mut memory[(at + offset) / 8];
            let mut le = word.to_le_bytes();
            le[(at + offset) % 8] = *byte;
            *word = u64::from_le_bytes(le);
        }
    }

    /// The sites of the made-up game.
    fn sites() -> &'static InputSites {
        Box::leak(Box::new(InputSites {
            frontend: 0x10,
            local_player: 0x18,
            pauses: [0x20, 0x21, 0x22],
            extra_pause: 0x28,
            modal: 0x30,
            hud: 0x38,
            hud_state: 0x40,
            ped_components: [0x48, 0x50, 0x58],
            registry: 0x60,
            ped_pools: [0x68, 0x70],
            engine_clock: 0x78,
            input_clock: 0x80,
            input_slots: 0x88,
            input_values: 0x98,
            input_owner: 0xA0,
            input_sources: 0xA8,
            mapping_classes: [0xB8, 0xC0, 0xC8],
            vehicle_components: [0xD0, 0xD8, 0xE0],
            vehicle_tags: 0xE8,
        }))
    }

    /// The made-up game in `memory` at `base`.
    struct Made<'a> {
        /// Its memory.
        memory: &'a mut [u64],
        /// Where the memory is.
        base: usize,
    }

    impl Made<'_> {
        /// `at` in the made-up game as an address, little-endian.
        fn address(&self, at: usize) -> [u8; 8] {
            u64::try_from(self.base + at).unwrap().to_le_bytes()
        }

        /// Makes mapping number `number` of input `input`, of the kind
        /// `class` (an offset the sites name, or another), live or not,
        /// reading `entries` of a source and a second source each.
        fn mapping(
            &mut self,
            number: usize,
            input: u16,
            class: usize,
            live: bool,
            entries: &[(u32, u32)],
        ) {
            let mapping = MAPPINGS + number * 0x60;
            let set = SETS + number * 0x80;
            let class = self.address(class);
            put(self.memory, mapping, &class);
            let head = self.address(set);
            put(self.memory, mapping + MAPPING_SOURCES_AT, &head);
            put(
                self.memory,
                mapping + MAPPING_INPUT_AT,
                &input.to_le_bytes(),
            );
            put(self.memory, mapping + MAPPING_LIVE_AT, &[u8::from(live)]);
            let count = u32::try_from(entries.len()).unwrap();
            put(self.memory, set, &count.to_le_bytes());
            put(self.memory, set + 4, &count.to_le_bytes());
            let first = self.address(set + 0x10);
            put(self.memory, set + 8, &first);
            for (index, (source, second)) in entries.iter().enumerate() {
                let at = set + 0x10 + index * 12;
                put(self.memory, at, &source.to_le_bytes());
                put(self.memory, at + 4, &second.to_le_bytes());
            }
        }

        /// Gives input `input` the mappings `numbers` as its own.
        fn own(&mut self, input: usize, numbers: &[usize]) {
            let value = VALUES + input * INPUT_VALUE_SIZE;
            let list = LISTS + input * 0x20;
            let count = u32::try_from(numbers.len()).unwrap();
            put(
                self.memory,
                value + INPUT_MAPPING_COUNT_AT,
                &count.to_le_bytes(),
            );
            let head = self.address(list);
            put(self.memory, value + INPUT_MAPPINGS_AT, &head);
            for (index, number) in numbers.iter().enumerate() {
                let mapping = self.address(MAPPINGS + number * 0x60);
                put(self.memory, list + index * 8, &mapping);
            }
        }

        /// Lists mapping `number` under the source table's record for
        /// `source`, the group's only record.
        fn listed(&mut self, source: u32, number: usize) {
            let record = GROUPS + SOURCE_RECORDS_AT;
            let list = LISTS + 0x100;
            put(self.memory, GROUPS, &[1]);
            put(self.memory, record, &source.to_le_bytes());
            put(self.memory, record + 0x0C, &1_u32.to_le_bytes());
            let head = self.address(list);
            put(self.memory, record + 0x10, &head);
            let mapping = self.address(MAPPINGS + number * 0x60);
            put(self.memory, list, &mapping);
        }

        /// Turns input `input` on or off.
        fn turn(&mut self, input: usize, on: bool) {
            let flags = if on { INPUT_ENABLED } else { 0 };
            put(
                self.memory,
                VALUES + input * INPUT_VALUE_SIZE + INPUT_FLAGS_AT,
                &[flags],
            );
        }
    }

    /// A made-up game whose inputs 1 to 3 are on, with an empty table of
    /// sources but for its one group.
    fn made_up(memory: &mut [u64], base: usize) -> Made<'_> {
        let mut made = Made { memory, base };
        put(made.memory, 0x94, &4_u32.to_le_bytes());
        let values = made.address(VALUES);
        put(made.memory, 0x98, &values);
        put(made.memory, 0xA8, &1_u32.to_le_bytes());
        let groups = made.address(GROUPS);
        put(made.memory, 0xB0, &groups);
        for record in 0..16 {
            put(made.memory, GROUPS + record, &[0x80]);
        }
        for (input, hash) in HASHES.into_iter().enumerate() {
            put(
                made.memory,
                VALUES + input * INPUT_VALUE_SIZE + INPUT_HASH_AT,
                &hash.to_le_bytes(),
            );
            made.turn(input, true);
        }
        made
    }

    /// An input's own live mapping reads the buttons of its entries read
    /// alone, not those held with another source nor the sticks; one the
    /// table lists under a pad source counts too; a mapping not live, of
    /// another kind, or of an input turned off reads nothing, and an input
    /// the game lacks none.
    #[test]
    fn reads_the_buttons_each_input_is_read_on() {
        assert!(ravana_sys::probe::install());
        let mut memory = vec![0_u64; 0x1400];
        let base = memory.as_mut_ptr().addr();
        let mut made = made_up(&mut memory, base);
        made.mapping(
            0,
            1,
            0xB8,
            true,
            &[
                (0x3006, NO_SECOND_SOURCE),
                (0x300A, 0x3006),
                (0x3012, NO_SECOND_SOURCE),
            ],
        );
        made.own(1, &[0]);
        made.mapping(1, 2, 0xC0, true, &[(0x3007, NO_SECOND_SOURCE)]);
        made.listed(0x3007, 1);
        made.mapping(2, 3, 0xC8, true, &[(0x300B, NO_SECOND_SOURCE)]);
        made.own(3, &[2]);
        let asked = [HASHES[1], HASHES[2], HASHES[3], 0x4444_4444];
        let live = Live::new(base, sites());
        assert_eq!(
            live.buttons_of(&asked),
            Some(vec![1 << 6, 1 << 7, 1 << 11, 0])
        );
        assert_eq!(live.live_of(&asked), Some(vec![true, true, true, false]));
        let mut made = Made {
            memory: &mut memory,
            base,
        };
        made.mapping(2, 3, 0xD0, true, &[(0x300B, NO_SECOND_SOURCE)]);
        made.mapping(1, 2, 0xC0, false, &[(0x3007, NO_SECOND_SOURCE)]);
        made.turn(1, false);
        assert_eq!(live.buttons_of(&asked), Some(vec![0, 0, 0, 0]));
        assert_eq!(
            live.live_of(&asked),
            Some(vec![false, false, true, false]),
            "a mapping of another kind is still live"
        );
        put(&mut memory, 0xA8, &5000_u32.to_le_bytes());
        assert_eq!(live.buttons_of(&asked), None);
    }
}
