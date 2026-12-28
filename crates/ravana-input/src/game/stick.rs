//! Which of the game's inputs read the right stick now: from the game's
//! table of sources, the mappings on the stick's two sources that are
//! live, of inputs the game has on. A minigame's lock, dial or reel, or a
//! script that turns the camera's look off while an input of its own
//! reads the stick, wants the stick; the camera then must not take the
//! mouse. The same table tells whether a script reads both triggers at
//! once, as a drill does, and whether a fight a script holds reads the
//! melee attacks and not the attack.

use ravana_sys::probe;
use ravana_title::sites::{
    INPUT_ENABLED, INPUT_FLAGS_AT, INPUT_HASH_AT, INPUT_VALUE_SIZE, MAPPING_INPUT_AT,
    MAPPING_LIVE_AT, PAD_BUTTON_SOURCES, RIGHT_STICK_SOURCES, SOURCE_GROUP_SIZE,
    SOURCE_RECORD_SIZE, SOURCE_RECORDS_AT,
};

use super::{Live, address, pointer};

/// The hashes of the names of the minigames' inputs that read the right
/// stick: locks picked, doors and cars broken into and wired, safes,
/// reels and stick turns.
const MINIGAME: [u32; 59] = [
    0xbd20_44f6,
    0x1aaa_e62a,
    0xf525_c202,
    0x1246_294e,
    0x74ff_6e36,
    0x4673_111e,
    0x156a_1e83,
    0x3fbc_7327,
    0x29a1_5842,
    0x3b5f_fbbf,
    0x70ca_58f7,
    0xbe62_6eee,
    0x3a2a_3a0d,
    0x328a_1525,
    0x1555_ec63,
    0x2707_8fc6,
    0x8a09_db13,
    0x648c_8cc1,
    0x5fde_e1b1,
    0xd3f0_d40b,
    0xdad4_75f7,
    0x52b7_edf0,
    0x4801_9021,
    0x726d_559c,
    0x037a_c5a7,
    0xb280_9c20,
    0x4f5d_818e,
    0x18a0_89ed,
    0xd14e_8d49,
    0xeb1e_b4a7,
    0xb136_57f0,
    0xe3a8_b753,
    0x501a_5fa9,
    0xf018_e9cd,
    0x44b8_ec6b,
    0x1d64_1655,
    0xfeb4_fa26,
    0x5b38_b6f0,
    0x2734_34c8,
    0xcfb8_8c0f,
    0x8fa2_9715,
    0xb720_b269,
    0x4fd4_e558,
    0x95f2_f193,
    0x39ce_21f8,
    0x4b91_c57f,
    0xd9f7_aa42,
    0xec39_4ec5,
    0xc8fc_9e85,
    0xc10a_564f,
    0x9d36_c09c,
    0x6a0b_5a46,
    0x5313_2d09,
    0x9d7d_c1dd,
    0xf24f_0cbc,
    0xb848_8108,
    0x8ca2_e22a,
    0xbba2_a415,
    0x64d0_4418,
];

/// The hashes of the names of the inputs that look around with the right
/// stick: on foot, each way alone, in a vehicle, at its guns, turrets and
/// under water, and while aiming.
const LOOK: [u32; 16] = [
    0xa987_235f,
    0xd204_7988,
    0xc065_1d40,
    0x8ed9_2e16,
    0x08f8_bc6d,
    0xa1eb_1353,
    0x3c38_ce23,
    0x1859_7a71,
    0xb6f3_e4fe,
    0x4825_60ee,
    0xb716_0a72,
    0x4525_d09f,
    0x627c_4619,
    0x469c_e271,
    0xea26_7869,
    0x0972_b621,
];

/// The hashes of the names of the inputs the weapon and radio wheel's
/// selection reads the right stick by: its stick's four ways, its axes and
/// the radial menus' two.
const WHEEL: [u32; 8] = [
    0x69CF_4B1F,
    0x7E8D_B55C,
    0x7043_CA3E,
    0x2CEB_131B,
    0xC3F3_5F77,
    0xD234_FBFA,
    0xBA60_039F,
    0x3909_48DC,
];

/// The hashes of the names of the inputs that turn what a screen shows
/// with the right stick while the camera's look stays live: a drone's
/// turn and a shop's preview, and the pool cue's aim, which reads the
/// stick's across beside the look.
const TURNED: [u32; 2] = [0x60c6_5eb4, 0xeafa_d9ba];

/// The hash of the name of the pool cue's stroke, which the game reads on
/// the left stick's up and down.
const STROKE: u32 = 0x0a44_dca3;

/// The hash of the name of the game's attack input, which shoots or, with
/// empty hands, punches.
const ATTACK: u32 = 0x07ce_1e61;

/// The hashes of the names of the game's melee attack inputs: the plain,
/// light, heavy and alternate ones.
const MELEE: [u32; 4] = [0xb2f3_77e8, 0x215b_d5f2, 0x72c2_88e6, 0x1bfc_061d];

/// The hashes of the names of the inputs a script reads the left and the
/// right trigger by.
const SCRIPT_TRIGGERS: [u32; 2] = [0x2B31_4A1E, 0x26E9_CD17];

/// The left and the right trigger's sources.
const TRIGGER_SOURCES: [u32; 2] = [PAD_BUTTON_SOURCES + 9, PAD_BUTTON_SOURCES + 12];

/// The bits of the source table's first word that count its groups.
const GROUP_COUNT_BITS: u32 = 0x0FFF_FFFF;

/// The most groups the source table is read for.
const MOST_GROUPS: usize = 4096;

/// The records a source group holds.
const RECORDS: usize = 16;

/// A record's kind byte at or past this: no source.
const NO_SOURCE: u8 = 0x80;

/// A source record's two lists of mappings: where each keeps its count,
/// and where its pointer.
const LISTS: [(usize, usize); 2] = [(0x0C, 0x10), (0x1C, 0x20)];

/// The most mappings one list is read for.
const MOST_MAPPINGS: usize = 256;

/// The most inputs the input table is taken to hold.
const MOST_INPUTS: usize = 100_000;

/// The inputs that read the right stick, as live mappings of inputs the
/// game has on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Readers {
    /// The first minigame input, by its name's hash.
    pub minigame: Option<u32>,
    /// An input that looks around reads it.
    pub look: bool,
    /// The first input of the weapon and radio wheel's selection, by its
    /// name's hash.
    pub wheel: Option<u32>,
    /// The first other input, by its name's hash.
    pub other: Option<u32>,
    /// The first input that turns what a screen shows, by its name's hash.
    pub turned: Option<u32>,
    /// Every input that reads it, by its name's hash, the first eight, the
    /// rest 0.
    pub heard: [u32; 8],
}

impl Readers {
    /// The input the stick is the game's for, by its name's hash, while it
    /// is the game's for something other than its camera: a minigame's
    /// input that reads it, or, while none looks around, the wheel's
    /// selection or any other input that reads it, on foot, `seated` saying
    /// whether the player sits in a vehicle, where a pointer held on the
    /// radio's list would keep changing the station. Scripts' minigames
    /// read the stick through inputs of their own: a breathing exercise
    /// turned the camera's look off and left the mouse turning a camera
    /// that no longer looked.
    #[must_use]
    pub(crate) const fn given_to(self, seated: bool) -> Option<u32> {
        if let Some(hash) = self.minigame {
            return Some(hash);
        }
        if self.look || seated {
            return None;
        }
        if let Some(hash) = self.wheel {
            return Some(hash);
        }
        self.other
    }

    /// The input that turns what a screen shows with the stick while the
    /// camera's look stays live, by its name's hash: a drone flown from a
    /// camera the game still turns behind it, whose turn the stick alone
    /// reaches; none while no look is live, where [`Self::given_to`] gives
    /// it the stick.
    #[must_use]
    pub(crate) const fn turned_while_looking(self) -> Option<u32> {
        if self.look { self.turned } else { None }
    }

    /// The inputs that read the stick, by their names' hashes, the first
    /// eight.
    pub(crate) fn heard(&self) -> impl Iterator<Item = u32> + '_ {
        self.heard.iter().copied().take_while(|hash| *hash != 0)
    }

    /// Counts the input named by `hash`.
    fn note(&mut self, hash: u32) {
        if !self.heard.contains(&hash)
            && let Some(free) = self.heard.iter_mut().find(|known| **known == 0)
        {
            *free = hash;
        }
        if TURNED.contains(&hash) {
            self.turned.get_or_insert(hash);
        }
        if MINIGAME.contains(&hash) {
            self.minigame.get_or_insert(hash);
        } else if LOOK.contains(&hash) {
            self.look = true;
        } else if WHEEL.contains(&hash) {
            self.wheel.get_or_insert(hash);
        } else {
            self.other.get_or_insert(hash);
        }
    }
}

impl Live {
    /// The game's inputs: where their values start, and how many; `None`
    /// while it has none.
    pub(super) fn inputs(&self) -> Option<(usize, usize)> {
        let values = self.global_pointer(self.sites.input_values)?;
        let count = usize::try_from(probe::read_u32(
            self.base + self.sites.input_values.checked_sub(4)?,
        )?)
        .ok()?;
        if values == 0 || count == 0 || count >= MOST_INPUTS {
            return None;
        }
        Some((address(values)?, count))
    }

    /// Whether the game has one of its melee attacks on while its attack
    /// is off, as in a fight a script holds; `None` when its inputs cannot
    /// be read.
    pub(crate) fn melee_only(&self) -> Option<bool> {
        let (values, count) = self.inputs()?;
        let mut attack = None;
        let mut melee = false;
        for input in 0..count {
            let value = values + input * INPUT_VALUE_SIZE;
            let hash = probe::read_u32(value + INPUT_HASH_AT)?;
            if hash == ATTACK || MELEE.contains(&hash) {
                let on = probe::read_u8(value + INPUT_FLAGS_AT)? & INPUT_ENABLED != 0;
                if hash == ATTACK {
                    attack = Some(on);
                } else {
                    melee |= on;
                }
            }
        }
        Some(melee && attack == Some(false))
    }

    /// Whether the game has the pool cue's stroke on, as while the cue is
    /// aimed at the ball; `None` when its inputs cannot be read.
    pub(crate) fn stroke_on(&self) -> Option<bool> {
        let (values, count) = self.inputs()?;
        for input in 0..count {
            let value = values + input * INPUT_VALUE_SIZE;
            if probe::read_u32(value + INPUT_HASH_AT)? == STROKE {
                return Some(probe::read_u8(value + INPUT_FLAGS_AT)? & INPUT_ENABLED != 0);
            }
        }
        Some(false)
    }

    /// Hands `visit` the address of each mapping the game's table of
    /// sources lists under a source `wanted` takes, live or not; `None`
    /// when the table, or `visit`, cannot read.
    pub(super) fn each_listed(
        &self,
        wanted: impl Fn(u32) -> bool,
        mut visit: impl FnMut(usize) -> Option<()>,
    ) -> Option<()> {
        let table = self.base + self.sites.input_sources;
        let groups = usize::try_from(probe::read_u32(table)? & GROUP_COUNT_BITS).ok()?;
        let first = probe::read_u64(table + 8)?;
        if groups == 0 || groups >= MOST_GROUPS || !pointer(first, 8) {
            return None;
        }
        let first = address(first)?;
        for group in 0..groups {
            let at = first + group * SOURCE_GROUP_SIZE;
            for record in 0..RECORDS {
                if probe::read_u8(at + record)? >= NO_SOURCE {
                    continue;
                }
                let record = at + SOURCE_RECORDS_AT + record * SOURCE_RECORD_SIZE;
                if wanted(probe::read_u32(record)?) {
                    each_mapping(record, &mut visit)?;
                }
            }
        }
        Some(())
    }

    /// Whether a script of the game reads both triggers now, as a drill's
    /// does: its left trigger input has a live mapping listed under the
    /// left trigger and its right trigger input one under the right, both
    /// inputs on; `None` when the game's tables cannot be read.
    pub(crate) fn script_triggers(&self) -> Option<bool> {
        let inputs = self.inputs()?;
        let mut both = true;
        for (hash, source) in SCRIPT_TRIGGERS.into_iter().zip(TRIGGER_SOURCES) {
            let mut found = false;
            self.each_listed(
                |listed| listed == source,
                |mapping| {
                    if probe::read_u8(mapping + MAPPING_LIVE_AT)? == 1 {
                        let input = usize::from(probe::read_u16(mapping + MAPPING_INPUT_AT)?);
                        found |= input_on(inputs, input) == Some(hash);
                    }
                    Some(())
                },
            )?;
            both &= found;
        }
        Some(both)
    }

    /// The inputs that read the right stick now; `None` when the game's
    /// tables cannot be read.
    pub(crate) fn stick_readers(&self) -> Option<Readers> {
        let inputs = self.inputs()?;
        let mut readers = Readers::default();
        self.each_listed(
            |source| RIGHT_STICK_SOURCES.contains(&source),
            |mapping| {
                if probe::read_u8(mapping + MAPPING_LIVE_AT)? == 1 {
                    let input = usize::from(probe::read_u16(mapping + MAPPING_INPUT_AT)?);
                    if let Some(hash) = input_on(inputs, input) {
                        readers.note(hash);
                    }
                }
                Some(())
            },
        )?;
        Some(readers)
    }
}

/// The hash of the name of input `input` of the inputs whose values
/// start at `values`, `count` of them, when the game has it on.
fn input_on((values, count): (usize, usize), input: usize) -> Option<u32> {
    if input >= count {
        return None;
    }
    let value = values + input * INPUT_VALUE_SIZE;
    let on = probe::read_u8(value + INPUT_FLAGS_AT)? & INPUT_ENABLED != 0;
    on.then(|| probe::read_u32(value + INPUT_HASH_AT)).flatten()
}

/// Hands `visit` the address of each mapping on the two lists of the
/// source record at `record`.
fn each_mapping(record: usize, visit: &mut impl FnMut(usize) -> Option<()>) -> Option<()> {
    for (count_at, list_at) in LISTS {
        let count = usize::try_from(probe::read_u32(record + count_at)?).ok()?;
        let list = probe::read_u64(record + list_at)?;
        if count == 0 || count > MOST_MAPPINGS || !pointer(list, 8) {
            continue;
        }
        let list = address(list)?;
        for index in 0..count {
            let mapping = probe::read_u64(list + index * 8)?;
            if pointer(mapping, 8) {
                visit(address(mapping)?)?;
            }
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::{LOOK, MINIGAME, Readers};
    use crate::game::Live;
    use ravana_title::sites::{
        INPUT_ENABLED, INPUT_FLAGS_AT, INPUT_HASH_AT, INPUT_VALUE_SIZE, InputSites,
        MAPPING_INPUT_AT, MAPPING_LIVE_AT, RIGHT_STICK_SOURCES, SOURCE_RECORDS_AT,
    };

    /// Where the made-up game keeps its input values.
    const VALUES: usize = 0x1000;

    /// Where the made-up game keeps its mappings, `0x50` bytes each.
    const MAPPINGS: usize = 0x3800;

    /// The made-up game's inputs 1 to 3: one that looks around, one of a
    /// minigame, and another.
    const HASHES: [u32; 4] = [0, LOOK[0], MINIGAME[40], 0x1234_5678];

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

    /// The made-up game in `memory`, at `base`: its inputs 1 to 3 on, each
    /// read by a live mapping on both of the right stick's sources.
    fn made_up(memory: &mut [u64], base: usize) {
        let address = |at: usize| u64::try_from(base + at).unwrap().to_le_bytes();
        let (groups, lists) = (0x2000, 0x3000);
        put(memory, 0x94, &4_u32.to_le_bytes());
        put(memory, 0x98, &address(VALUES));
        put(memory, 0xA8, &1_u32.to_le_bytes());
        put(memory, 0xB0, &address(groups));
        for (input, hash) in HASHES.into_iter().enumerate() {
            let value = VALUES + input * INPUT_VALUE_SIZE;
            put(memory, value + INPUT_HASH_AT, &hash.to_le_bytes());
            put(memory, value + INPUT_FLAGS_AT, &[INPUT_ENABLED]);
        }
        for record in 2..16 {
            put(memory, groups + record, &[0x80]);
        }
        for (record, source) in RIGHT_STICK_SOURCES.into_iter().enumerate() {
            let at = groups + SOURCE_RECORDS_AT + record * 0x78;
            let list = lists + record * 0x20;
            put(memory, at, &source.to_le_bytes());
            put(memory, at + 0x0C, &3_u32.to_le_bytes());
            put(memory, at + 0x10, &address(list));
            for input in 1..4_u16 {
                let mapping = MAPPINGS + (record * 4 + usize::from(input)) * 0x50;
                put(memory, list + usize::from(input - 1) * 8, &address(mapping));
                put(memory, mapping + MAPPING_INPUT_AT, &input.to_le_bytes());
                put(memory, mapping + MAPPING_LIVE_AT, &[1]);
            }
        }
    }

    /// Makes input `input`'s mappings in `memory` live or not.
    fn set_live(memory: &mut [u64], input: usize, live: bool) {
        for record in 0..2 {
            let mapping = MAPPINGS + (record * 4 + input) * 0x50;
            put(memory, mapping + MAPPING_LIVE_AT, &[u8::from(live)]);
        }
    }

    /// Turns input `input` in `memory` off.
    fn turn_off(memory: &mut [u64], input: usize) {
        put(
            memory,
            VALUES + input * INPUT_VALUE_SIZE + INPUT_FLAGS_AT,
            &[0],
        );
    }

    /// The stick is given while a minigame's input is live and on, or
    /// another input with no look live, and not otherwise; a table past its
    /// bounds reads as nothing.
    #[test]
    fn gives_the_stick_to_minigames_and_inputs_without_look() {
        assert!(ravana_sys::probe::install());
        let mut memory = vec![0_u64; 0x2000];
        let base = memory.as_mut_ptr().addr();
        made_up(&mut memory, base);
        let live = Live::new(base, sites());
        let readers = live.stick_readers().unwrap();
        let all = Readers {
            minigame: Some(MINIGAME[40]),
            look: true,
            wheel: None,
            other: Some(0x1234_5678),
            turned: None,
            heard: [LOOK[0], MINIGAME[40], 0x1234_5678, 0, 0, 0, 0, 0],
        };
        assert_eq!(readers, all);
        assert_eq!(readers.heard().count(), 3);
        assert_eq!(readers.given_to(false), Some(MINIGAME[40]));
        set_live(&mut memory, 2, false);
        assert!(
            live.stick_readers().unwrap().given_to(false).is_none(),
            "the camera keeps it while it looks"
        );
        set_live(&mut memory, 1, false);
        assert_eq!(
            live.stick_readers().unwrap().given_to(false),
            Some(0x1234_5678),
            "with no look live, any input that reads the stick has the mouse"
        );
        turn_off(&mut memory, 3);
        assert!(
            live.stick_readers().unwrap().given_to(false).is_none(),
            "an input turned off reads nothing"
        );
        set_live(&mut memory, 2, true);
        turn_off(&mut memory, 2);
        assert!(live.stick_readers().unwrap().given_to(false).is_none());
        put(&mut memory, 0xA8, &5000_u32.to_le_bytes());
        assert_eq!(live.stick_readers(), None);
    }

    /// An input that turns what a screen shows is named only while a look
    /// is live beside it; with none live the stick is given to it as any
    /// other input.
    #[test]
    fn a_screen_turned_beside_the_look_is_named() {
        let beside = Readers {
            look: true,
            other: Some(super::TURNED[0]),
            turned: Some(super::TURNED[0]),
            ..Readers::default()
        };
        assert_eq!(beside.turned_while_looking(), Some(super::TURNED[0]));
        assert_eq!(beside.given_to(false), None);
        let alone = Readers {
            look: false,
            ..beside
        };
        assert_eq!(alone.turned_while_looking(), None);
        assert_eq!(alone.given_to(false), Some(super::TURNED[0]));
        let mut cue = Readers::default();
        cue.note(LOOK[0]);
        cue.note(0xeafa_d9ba);
        assert_eq!(cue.turned_while_looking(), Some(0xeafa_d9ba));
    }

    /// A script reads both triggers while its left trigger input has a
    /// live mapping under the left trigger and its right trigger input one
    /// under the right, both on; not with either mapping dead or input off,
    /// nor with each under the other's trigger.
    #[test]
    fn both_triggers_read_by_a_script() {
        use super::{SCRIPT_TRIGGERS, TRIGGER_SOURCES};
        assert!(ravana_sys::probe::install());
        let mut memory = vec![0_u64; 0x2000];
        let base = memory.as_mut_ptr().addr();
        made_up(&mut memory, base);
        let live = Live::new(base, sites());
        let record = |at: usize| 0x2000 + SOURCE_RECORDS_AT + at * 0x78;
        let mapping = |at: usize, input: usize| MAPPINGS + (at * 4 + input) * 0x50;
        for (input, hash) in [(1, SCRIPT_TRIGGERS[0]), (2, SCRIPT_TRIGGERS[1])] {
            put(
                &mut memory,
                VALUES + input * INPUT_VALUE_SIZE + INPUT_HASH_AT,
                &hash.to_le_bytes(),
            );
        }
        put(&mut memory, record(0), &TRIGGER_SOURCES[0].to_le_bytes());
        put(&mut memory, record(1), &TRIGGER_SOURCES[1].to_le_bytes());
        assert_eq!(live.script_triggers(), Some(true));
        put(&mut memory, mapping(1, 2) + MAPPING_LIVE_AT, &[0]);
        assert_eq!(live.script_triggers(), Some(false), "the right one dead");
        put(&mut memory, mapping(1, 2) + MAPPING_LIVE_AT, &[1]);
        turn_off(&mut memory, 1);
        assert_eq!(live.script_triggers(), Some(false), "the left one off");
        put(
            &mut memory,
            VALUES + INPUT_VALUE_SIZE + INPUT_FLAGS_AT,
            &[INPUT_ENABLED],
        );
        put(&mut memory, record(0), &TRIGGER_SOURCES[1].to_le_bytes());
        put(&mut memory, record(1), &TRIGGER_SOURCES[0].to_le_bytes());
        put(&mut memory, mapping(1, 1) + MAPPING_LIVE_AT, &[0]);
        put(&mut memory, mapping(0, 2) + MAPPING_LIVE_AT, &[0]);
        assert_eq!(
            live.script_triggers(),
            Some(false),
            "each under the other's"
        );
    }

    /// The wheel's selection reading the stick with no look gives it the
    /// pointer on foot and not in a vehicle, where the radio's list reads
    /// it; a minigame's input still wins in a vehicle.
    #[test]
    fn the_wheels_stick_is_given_only_on_foot() {
        use super::WHEEL;
        let mut readers = Readers::default();
        readers.note(WHEEL[0]);
        readers.note(0x1234_5678);
        assert_eq!(readers.given_to(false), Some(WHEEL[0]));
        assert_eq!(readers.given_to(true), None);
        readers.note(MINIGAME[0]);
        assert_eq!(readers.given_to(true), Some(MINIGAME[0]));
        let mut looking = Readers::default();
        looking.note(WHEEL[4]);
        looking.note(LOOK[0]);
        assert_eq!(looking.given_to(false), None);
    }

    /// A script's own input that reads the stick, with no look live, gives
    /// it the pointer on foot, as a breathing exercise needs; not in a
    /// vehicle, not while a look is live, and the wheel's selection first.
    #[test]
    fn scripts_own_inputs_take_the_stick_without_a_look() {
        use super::WHEEL;
        let mut script = Readers::default();
        script.note(0xa6b7_69e9);
        assert_eq!(script.given_to(false), Some(0xa6b7_69e9));
        assert_eq!(script.given_to(true), None);
        let mut looking = script;
        looking.note(LOOK[0]);
        assert_eq!(looking.given_to(false), None);
        script.note(WHEEL[5]);
        assert_eq!(script.given_to(false), Some(WHEEL[5]));
    }

    /// The left button is the melee attack's while the game has a melee
    /// attack on and its attack off, and not while its attack is on or no
    /// melee attack is.
    #[test]
    fn melee_only_while_attack_is_off() {
        use super::{ATTACK, MELEE};
        assert!(ravana_sys::probe::install());
        let mut memory = vec![0_u64; 0x2000];
        let base = memory.as_mut_ptr().addr();
        made_up(&mut memory, base);
        let live = Live::new(base, sites());
        put(
            &mut memory,
            VALUES + INPUT_VALUE_SIZE + INPUT_HASH_AT,
            &ATTACK.to_le_bytes(),
        );
        put(
            &mut memory,
            VALUES + 2 * INPUT_VALUE_SIZE + INPUT_HASH_AT,
            &MELEE[1].to_le_bytes(),
        );
        assert_eq!(live.melee_only(), Some(false), "both on");
        turn_off(&mut memory, 1);
        assert_eq!(live.melee_only(), Some(true), "attack off, melee on");
        turn_off(&mut memory, 2);
        assert_eq!(live.melee_only(), Some(false), "neither on");
    }

    /// The cue's stroke reads as on while the game has its input on, off
    /// once the input is off, and off while the game has no such input.
    #[test]
    fn stroke_on_while_its_input_is() {
        use super::STROKE;
        assert!(ravana_sys::probe::install());
        let mut memory = vec![0_u64; 0x2000];
        let base = memory.as_mut_ptr().addr();
        made_up(&mut memory, base);
        let live = Live::new(base, sites());
        assert_eq!(live.stroke_on(), Some(false), "no such input");
        put(
            &mut memory,
            VALUES + INPUT_VALUE_SIZE + INPUT_HASH_AT,
            &STROKE.to_le_bytes(),
        );
        assert_eq!(live.stroke_on(), Some(true), "on");
        turn_off(&mut memory, 1);
        assert_eq!(live.stroke_on(), Some(false), "off");
    }
}
