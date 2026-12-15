//! Tests of the bridge to the game's keyboard device against a made-up
//! control system in memory: its inputs, a table of sources with one group,
//! mappings and their sets of sources, and the system's functions answered
//! by a made-up engine that works on that memory.

use std::cell::{Cell, RefCell};

use ravana_title::hooks::{
    CONTEXT_FRESH, MAPPING_CONTEXT, MAPPING_RESULTS, MAPPING_STAMP, MAPPING_STATES,
    MAPPING_STATES_COUNT, MAPPING_STATES_ROOM,
};
use ravana_title::sites::{
    INPUT_ENABLED, INPUT_FLAGS_AT, INPUT_HASH_AT, INPUT_MAPPING_COUNT_AT, INPUT_MAPPINGS_AT,
    INPUT_VALUE_SIZE, InputSites, MAPPING_INPUT_AT, MAPPING_LIVE_AT, MAPPING_SOURCES_AT,
    NO_SECOND_SOURCE, SOURCE_RECORDS_AT,
};

use super::{Bridge, Engine, JUMP};
use crate::game::Live;
use crate::native::Native;

/// Where the made-up memory keeps its parts.
mod at {
    /// The inputs' values.
    pub(super) const VALUES: usize = 0x1000;
    /// The one group of sources.
    pub(super) const GROUP: usize = 0x2000;
    /// The lists of the records, 0x20 apart.
    pub(super) const LISTS: usize = 0x2800;
    /// The aim's mapping.
    pub(super) const AIM: usize = 0x3000;
    /// The jump's mapping.
    pub(super) const JUMPING: usize = 0x3080;
    /// The mappings' context.
    pub(super) const CONTEXT: usize = 0x3400;
    /// The aim's set of sources.
    pub(super) const SET: usize = 0x3500;
    /// The aim's states.
    pub(super) const STATES: usize = 0x3600;
    /// The inputs' own lists of mappings, 0x20 apart.
    pub(super) const OWN: usize = 0x3700;
    /// The memory the made-up engine hands out.
    pub(super) const ARENA: usize = 0x5000;
    /// The end of the memory.
    pub(super) const END: usize = 0x8000;
}

/// The made-up game's inputs 1 to 4: a car's aim, the jump, and the next
/// and the previous weapon.
const HASHES: [u32; 5] = [0, 0x6777_B840, JUMP, 0xFD0F_0C2C, 0xCC10_75A7];

/// The sources the made-up group keeps records of, by place.
const RECORDS: [u32; 6] = [0x3009, 0x1028, 0x1020, 0x1021, 0x2208, 0x300B];

/// The made-up memory: its words, where they lie, and where the next
/// allocation goes.
struct Memory {
    /// The words.
    words: Vec<u64>,
    /// Where the first lies.
    base: usize,
    /// Where the next allocation goes, as an offset.
    next: Cell<usize>,
}

impl Memory {
    /// Zeros to [`at::END`].
    fn new() -> Self {
        let mut words = vec![0_u64; at::END / 8];
        let base = words.as_mut_ptr().expose_provenance();
        Self {
            words,
            base,
            next: Cell::new(at::ARENA),
        }
    }

    /// The address of offset `at`, inside the memory.
    fn at(&self, at: usize) -> usize {
        assert!(at <= self.words.len() * 8);
        self.base + at
    }

    /// Whether the `length` bytes at the address `address` lie in the
    /// memory.
    fn holds(&self, address: usize, length: usize) -> bool {
        address >= self.base && address + length <= self.base + self.words.len() * 8
    }

    /// Writes `bytes` at the address `address`, in the memory.
    fn put(&self, address: usize, bytes: &[u8]) {
        assert!(self.holds(address, bytes.len()));
        assert!(ravana_sys::safe::write(address, bytes));
    }

    /// Writes the word `value` at offset `at`.
    fn word(&self, at: usize, value: u32) {
        self.put(self.at(at), &value.to_le_bytes());
    }

    /// Writes the address of offset `to` at offset `at`.
    fn point(&self, at: usize, to: usize) {
        let address = u64::try_from(self.at(to)).unwrap();
        self.put(self.at(at), &address.to_le_bytes());
    }

    /// The word at the address `address`, in the memory.
    fn read32(&self, address: usize) -> u32 {
        assert!(self.holds(address, 4));
        ravana_sys::probe::read_u32(address).unwrap()
    }

    /// The pointer at the address `address`, in the memory.
    fn read64(&self, address: usize) -> usize {
        assert!(self.holds(address, 8));
        usize::try_from(ravana_sys::probe::read_u64(address).unwrap()).unwrap()
    }

    /// The entries of the set of sources at the address `set`.
    fn entries(&self, set: usize) -> Vec<(u32, u32, u32)> {
        let count = self.read32(set + 4);
        let entries = self.read64(set + 8);
        (0..usize::try_from(count).unwrap())
            .map(|place| {
                let entry = entries + place * 12;
                (
                    self.read32(entry),
                    self.read32(entry + 4),
                    self.read32(entry + 8),
                )
            })
            .collect()
    }

    /// The list of the record of `source`, list A or B, by the address of
    /// its count's word less four.
    fn list(&self, source: u32, which: usize) -> usize {
        let place = RECORDS.iter().position(|known| *known == source).unwrap();
        self.at(at::GROUP + SOURCE_RECORDS_AT + place * 0x78 + 8 + which * 0x10)
    }

    /// The mappings on the list at `list`.
    fn listed(&self, list: usize) -> Vec<usize> {
        let count = self.read32(list + 4);
        (0..usize::try_from(count).unwrap())
            .map(|place| self.read64(self.read64(list + 8) + place * 8))
            .collect()
    }
}

/// What the made-up engine was asked.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Asked {
    /// A mapping made: its context, its set and its id.
    Make(usize, usize, [u8; 4]),
    /// A mapping made live or not.
    Live(usize, bool),
    /// A source fed: the source, the flags and the value.
    Feed(u32, u32, f32),
    /// The keyboard device subscribed.
    Subscribe,
}

/// A made-up engine working on [`Memory`].
struct Made<'a> {
    /// The memory.
    memory: &'a Memory,
    /// What the subscriptions name.
    devices: Cell<[u8; 8]>,
    /// What it was asked, in order.
    asked: RefCell<Vec<Asked>>,
    /// The lock's depth, and how often it was taken.
    locks: Cell<(i32, u32)>,
}

impl Engine for Made<'_> {
    /// Hands out the arena on 16 bytes.
    fn allocate(&self, size: usize) -> usize {
        let at = self.memory.next.get();
        self.memory.next.set((at + size).next_multiple_of(16));
        assert!(self.memory.next.get() <= at::END);
        self.memory.at(at)
    }

    /// The group's record of the source.
    fn find(&self, source: u32) -> Option<(usize, u32)> {
        let place = RECORDS.iter().position(|known| *known == source)?;
        Some((self.memory.at(at::GROUP), u32::try_from(place).ok()?))
    }

    /// Appends to the list, giving it room in the arena when it has none.
    fn append(&self, _record: usize, list: usize, mapping: usize) {
        let count = self.memory.read32(list + 4);
        if count == 0 {
            let room = self.allocate(16 * 8);
            self.memory
                .put(list + 8, &u64::try_from(room).unwrap().to_le_bytes());
        }
        let entries = self.memory.read64(list + 8);
        let slot = entries + usize::try_from(count).unwrap() * 8;
        self.memory
            .put(slot, &u64::try_from(mapping).unwrap().to_le_bytes());
        self.memory.put(list + 4, &(count + 1).to_le_bytes());
    }

    /// A mapping in the arena reading the set, not live.
    fn make(&self, context: usize, sources: usize, id: [u8; 4]) -> usize {
        self.asked
            .borrow_mut()
            .push(Asked::Make(context, sources, id));
        let mapping = self.allocate(0x80);
        self.memory.put(
            mapping + MAPPING_SOURCES_AT,
            &u64::try_from(sources).unwrap().to_le_bytes(),
        );
        self.memory.put(mapping + MAPPING_INPUT_AT, &id[..2]);
        mapping
    }

    /// Writes the live byte.
    fn set_live(&self, mapping: usize, live: bool) {
        self.asked.borrow_mut().push(Asked::Live(mapping, live));
        self.memory
            .put(mapping + MAPPING_LIVE_AT, &[u8::from(live)]);
    }

    /// Kept.
    fn feed(&self, state: &mut f32, source: u32, flags: u32, value: f32) {
        *state = value;
        self.asked
            .borrow_mut()
            .push(Asked::Feed(source, flags, value));
    }

    /// Kept, and the device named in a free subscription.
    fn subscribe(&self) {
        self.asked.borrow_mut().push(Asked::Subscribe);
    }

    /// What the subscriptions name.
    fn subscribed(&self) -> Option<[u8; 8]> {
        Some(self.devices.get())
    }

    /// Counted.
    fn lock(&self) {
        let (depth, taken) = self.locks.get();
        self.locks.set((depth + 1, taken + 1));
    }

    /// Counted.
    fn unlock(&self) {
        let (depth, taken) = self.locks.get();
        self.locks.set((depth - 1, taken));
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

/// A made-up control system: its inputs on, the aim's plain mapping live
/// and listed under the left trigger, reading it in mode 5 with one state,
/// and the jump's live mapping, both in one context with a fresh state of
/// 3, the jump's stamp 7; the weapons have no mapping.
fn system(memory: &Memory) {
    memory.word(0x94, u32::try_from(HASHES.len()).unwrap());
    memory.point(0x98, at::VALUES);
    memory.word(0xA8, 1);
    memory.point(0xB0, at::GROUP);
    for (input, hash) in HASHES.iter().enumerate() {
        let value = at::VALUES + input * INPUT_VALUE_SIZE;
        memory.word(value + INPUT_HASH_AT, *hash);
        memory.put(memory.at(value + INPUT_FLAGS_AT), &[INPUT_ENABLED]);
    }
    for record in 0..16 {
        let kind = if record < RECORDS.len() { 0 } else { 0x80 };
        memory.put(memory.at(at::GROUP + record), &[kind]);
    }
    for (place, source) in RECORDS.iter().enumerate() {
        memory.word(at::GROUP + SOURCE_RECORDS_AT + place * 0x78, *source);
    }
    memory.word(at::CONTEXT + CONTEXT_FRESH, 3);
    for (mapping, input) in [(at::AIM, 1_u16), (at::JUMPING, 2)] {
        memory.point(mapping, 0xB8);
        memory.point(mapping + MAPPING_CONTEXT, at::CONTEXT);
        memory.put(memory.at(mapping + MAPPING_INPUT_AT), &input.to_le_bytes());
        memory.put(memory.at(mapping + MAPPING_LIVE_AT), &[1]);
        let own = at::OWN + usize::from(input) * 0x20;
        let value = at::VALUES + usize::from(input) * INPUT_VALUE_SIZE;
        memory.word(value + INPUT_MAPPING_COUNT_AT, 1);
        memory.point(value + INPUT_MAPPINGS_AT, own);
        memory.point(own, mapping);
    }
    memory.put(memory.at(at::JUMPING + MAPPING_STAMP), &[7]);
    memory.word(at::SET, 1);
    memory.word(at::SET + 4, 1);
    memory.point(at::SET + 8, at::SET + 0x10);
    memory.word(at::SET + 0x10, 0x3009);
    memory.word(at::SET + 0x14, NO_SECOND_SOURCE);
    memory.word(at::SET + 0x18, 5);
    memory.point(at::AIM + MAPPING_SOURCES_AT, at::SET);
    memory.word(at::AIM + MAPPING_RESULTS, 1);
    memory.word(at::AIM + MAPPING_STATES_ROOM, 1);
    memory.word(at::AIM + MAPPING_STATES_COUNT, 1);
    memory.point(at::AIM + MAPPING_STATES, at::STATES);
    memory.put(memory.at(at::STATES), &0x77_u64.to_le_bytes());
    let list = memory.list(0x3009, 0);
    memory.put(list + 4, &1_u32.to_le_bytes());
    let entries = u64::try_from(memory.at(at::LISTS)).unwrap();
    memory.put(list + 8, &entries.to_le_bytes());
    memory.point(at::LISTS, at::AIM);
}

/// A made-up engine on `memory`, a pad and the keyboard device subscribed.
fn engine(memory: &Memory) -> Made<'_> {
    Made {
        memory,
        devices: Cell::new([3, 0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]),
        asked: RefCell::new(Vec::new()),
        locks: Cell::new((0, 0)),
    }
}

/// A plain mapping of the aim reads the keyboard device's button as well:
/// its set and its states copied one longer, the original set left as it
/// was, the source added in the pad's mode and its state fresh, and the
/// live mapping listed under the source as it is under the trigger; looked
/// over again, nothing changes; put back, the mapping is as it was.
#[test]
fn a_plain_mapping_reads_the_keyboard_device_too() {
    assert!(ravana_sys::probe::install());
    let memory = Memory::new();
    system(&memory);
    let made = engine(&memory);
    let live = Live::new(memory.base, sites());
    let mut bridge = Bridge::default();
    let aim = memory.at(at::AIM);
    bridge.patch(&live, &made, aim, Native::VehicleAim);
    let set = memory.read64(aim + MAPPING_SOURCES_AT);
    assert_ne!(set, memory.at(at::SET));
    assert_eq!(
        memory.entries(set),
        [(0x3009, NO_SECOND_SOURCE, 5), (0x1028, NO_SECOND_SOURCE, 5)]
    );
    assert_eq!(memory.read32(set), 2, "room");
    assert_eq!(
        memory.entries(memory.at(at::SET)),
        [(0x3009, NO_SECOND_SOURCE, 5)]
    );
    assert_eq!(memory.read32(aim + MAPPING_STATES_COUNT), 2);
    assert_eq!(memory.read32(aim + MAPPING_STATES_ROOM), 2);
    let states = memory.read64(aim + MAPPING_STATES);
    assert_eq!(memory.read64(states), 0x77);
    assert_eq!(memory.read64(states + 8), 3);
    assert_eq!(memory.listed(memory.list(0x1028, 0)), [aim]);
    assert_eq!(memory.listed(memory.list(0x1028, 1)), Vec::<usize>::new());
    assert_eq!(bridge.reads[Native::VehicleAim.index()], [true, false]);
    let used = memory.next.get();
    bridge.patch(&live, &made, aim, Native::VehicleAim);
    assert_eq!(memory.next.get(), used, "looked over again");
    assert_eq!(memory.listed(memory.list(0x1028, 0)), [aim]);
    assert_eq!(bridge.undo(), (1, 0));
    assert_eq!(memory.read64(aim + MAPPING_SOURCES_AT), memory.at(at::SET));
    assert_eq!(memory.read64(aim + MAPPING_STATES), memory.at(at::STATES));
    assert_eq!(memory.read32(aim + MAPPING_STATES_COUNT), 1);
    assert_eq!(memory.read32(aim + MAPPING_STATES_ROOM), 1);
    assert_eq!(made.locks.get(), (0, 0), "no call into the game");
}

/// A mapping the game gave a new set is given the source again; one put
/// back after the game changed its set is left as the game has it.
#[test]
fn a_set_the_game_changed_is_its_own() {
    assert!(ravana_sys::probe::install());
    let memory = Memory::new();
    system(&memory);
    let made = engine(&memory);
    let live = Live::new(memory.base, sites());
    let mut bridge = Bridge::default();
    let aim = memory.at(at::AIM);
    bridge.patch(&live, &made, aim, Native::VehicleAim);
    memory.point(at::AIM + MAPPING_SOURCES_AT, at::SET);
    memory.word(at::AIM + MAPPING_STATES_COUNT, 1);
    memory.word(at::AIM + MAPPING_STATES_ROOM, 1);
    memory.point(at::AIM + MAPPING_STATES, at::STATES);
    bridge.patch(&live, &made, aim, Native::VehicleAim);
    let ours = memory.read64(aim + MAPPING_SOURCES_AT);
    assert_ne!(ours, memory.at(at::SET), "given the source again");
    assert_eq!(bridge.patched.len(), 1);
    let theirs = memory.at(at::ARENA + 0x1000);
    memory.put(
        aim + MAPPING_SOURCES_AT,
        &u64::try_from(theirs).unwrap().to_le_bytes(),
    );
    assert_eq!(bridge.undo(), (0, 0));
    assert_eq!(memory.read64(aim + MAPPING_SOURCES_AT), theirs);
}

/// A graded mapping reads the keyboard device's combo source beside each
/// of the pad's buttons read alone, not a stick or a button held with
/// another, its states left as they were.
#[test]
fn a_graded_mapping_reads_the_combo_beside_the_pad() {
    assert!(ravana_sys::probe::install());
    let memory = Memory::new();
    system(&memory);
    let made = engine(&memory);
    let live = Live::new(memory.base, sites());
    let aim = memory.at(at::AIM);
    memory.point(at::AIM, 0xC0);
    memory.word(at::SET, 3);
    memory.word(at::SET + 4, 3);
    let entries: [(u32, u32, u32); 3] = [
        (0x300B, NO_SECOND_SOURCE, 0),
        (0x3012, NO_SECOND_SOURCE, 0),
        (0x3005, 0x300A, 0),
    ];
    for (place, (source, second, mode)) in entries.iter().enumerate() {
        memory.word(at::SET + 0x10 + place * 12, *source);
        memory.word(at::SET + 0x14 + place * 12, *second);
        memory.word(at::SET + 0x18 + place * 12, *mode);
    }
    let mut bridge = Bridge::default();
    bridge.patch(&live, &made, aim, Native::VehicleAim);
    let set = memory.read64(aim + MAPPING_SOURCES_AT);
    assert_eq!(
        memory.entries(set),
        [
            (0x300B, 0x2208, 0),
            (0x3012, NO_SECOND_SOURCE, 0),
            (0x3005, 0x300A, 0)
        ]
    );
    assert_eq!(memory.read64(aim + MAPPING_STATES), memory.at(at::STATES));
    assert_eq!(bridge.reads[Native::VehicleAim.index()], [false, true]);
    assert_eq!(bridge.undo(), (1, 0));
    assert_eq!(memory.read64(aim + MAPPING_SOURCES_AT), memory.at(at::SET));
}

/// The weapons, which have no mapping, get one made in the jump's context
/// with its stamp, reading their buttons; made live while the jump is and
/// listed under their sources once; let go when the jump is not; put back,
/// they are let go and taken off the lists.
#[test]
fn the_weapons_get_mappings_that_follow_the_jump() {
    assert!(ravana_sys::probe::install());
    let memory = Memory::new();
    system(&memory);
    let made = engine(&memory);
    let live = Live::new(memory.base, sites());
    let mut bridge = Bridge::default();
    let wanted = Native::NextWeapon.bit() | Native::PreviousWeapon.bit();
    bridge.scan(&live, &made, wanted);
    let makes: Vec<Asked> = made
        .asked
        .borrow()
        .iter()
        .copied()
        .filter(|asked| matches!(asked, Asked::Make(..)))
        .collect();
    assert_eq!(makes.len(), 2);
    let context = memory.at(at::CONTEXT);
    let mut mappings = Vec::new();
    for (asked, (number, source)) in makes.iter().zip([(3_u8, 0x1020), (4, 0x1021)]) {
        let Asked::Make(from, set, id) = *asked else {
            unreachable!()
        };
        assert_eq!((from, id), (context, [number, 0, 7, 0]));
        assert_eq!(memory.entries(set), [(source, NO_SECOND_SOURCE, 0)]);
    }
    for made_mapping in &bridge.made {
        mappings.push(made_mapping.mapping);
    }
    made.asked.borrow_mut().clear();
    bridge.keep_made(&live, &made);
    bridge.keep_made(&live, &made);
    assert_eq!(
        *made.asked.borrow(),
        [
            Asked::Live(mappings[0], true),
            Asked::Live(mappings[1], true)
        ]
    );
    assert_eq!(memory.listed(memory.list(0x1020, 0)), [mappings[0]]);
    assert_eq!(memory.listed(memory.list(0x1021, 0)), [mappings[1]]);
    memory.put(memory.at(at::JUMPING + MAPPING_LIVE_AT), &[0]);
    made.asked.borrow_mut().clear();
    bridge.keep_made(&live, &made);
    assert_eq!(
        *made.asked.borrow(),
        [
            Asked::Live(mappings[0], false),
            Asked::Live(mappings[1], false)
        ]
    );
    bridge.scan(&live, &made, wanted);
    assert_eq!(bridge.made.len(), 2, "made once");
    bridge.keep_made(&live, &made);
    made.asked.borrow_mut().clear();
    assert_eq!(bridge.undo(), (0, 2));
    assert!(made.asked.borrow().is_empty(), "no call into the game");
    assert_eq!(memory.listed(memory.list(0x1020, 0)), Vec::<usize>::new());
    assert_eq!(memory.listed(memory.list(0x1021, 0)), Vec::<usize>::new());
    for mapping in mappings {
        assert_eq!(
            ravana_sys::probe::read_u8(mapping + MAPPING_LIVE_AT),
            Some(0)
        );
    }
}

/// The sources the game reads are fed only when what the keys hold
/// changes: down as a button, up again, and beside a pad's button with
/// the combo's flags.
#[test]
fn sources_are_fed_as_they_change() {
    let memory = Memory::new();
    let made = engine(&memory);
    let mut bridge = Bridge::default();
    let aim = Native::VehicleAim;
    bridge.reads[aim.index()] = [true, true];
    bridge.feed(&made, aim.bit());
    bridge.feed(&made, aim.bit());
    bridge.feed(&made, 0);
    assert_eq!(
        *made.asked.borrow(),
        [
            Asked::Feed(0x1028, 7, 1.0),
            Asked::Feed(0x2208, 3, 1.0),
            Asked::Feed(0x1028, 0xB, 0.0),
            Asked::Feed(0x2208, 3, 0.0)
        ]
    );
}

/// The keyboard device is asked for while a pad is subscribed and it is
/// not; once it is, the mappings are looked over under the lock; with no
/// pad nothing is asked, and with no action wanted nothing happens.
#[test]
fn the_keyboard_device_is_subscribed_beside_a_pad() {
    assert!(ravana_sys::probe::install());
    let memory = Memory::new();
    system(&memory);
    let made = engine(&memory);
    let live = Live::new(memory.base, sites());
    let mut bridge = Bridge::default();
    let wanted = Native::NextWeapon.bit();
    made.devices.set([0xFF; 8]);
    bridge.frame(&live, &made, wanted, 0);
    assert!(made.asked.borrow().is_empty());
    made.devices
        .set([3, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
    bridge.frame(&live, &made, wanted, 0);
    assert_eq!(*made.asked.borrow(), [Asked::Subscribe]);
    assert_eq!(made.locks.get(), (0, 0));
    made.devices.set([3, 0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
    bridge.frame(&live, &made, wanted, 0);
    assert_eq!(made.locks.get(), (0, 1));
    assert_eq!(bridge.made.len(), 1);
    let mut idle = Bridge::default();
    made.asked.borrow_mut().clear();
    idle.frame(&live, &made, 0, Native::NextWeapon.bit());
    assert!(made.asked.borrow().is_empty());
}
