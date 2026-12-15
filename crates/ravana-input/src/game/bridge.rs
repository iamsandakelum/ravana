//! Mappings on the game's own keyboard device for what the pad cannot press
//! without pressing more. Once a pad is subscribed, the control system is
//! asked to read the keyboard device too; a mapping of an input the pad
//! shares a button for is given a source of the device as well, its set of
//! sources copied with the source added, never changed where it lies; an
//! input the pad has no mapping for at all, as the next and the previous
//! weapon, gets one made, live while the jump is, as on foot. Each frame of
//! the game's input update, on its input thread and under the system's
//! lock, the mappings are kept so, and the device's sources take what the
//! keys hold. Every change of the game's memory is kept with what it
//! replaced, and [`Bridge::undo`] puts each back where the game has not
//! changed it since, as the process ends, with guarded writes alone and no
//! call into the game, whose control system may be gone by then.

use std::sync::atomic::{Ordering, fence};
use std::sync::{Mutex, PoisonError};

use ravana_sys::probe;
use ravana_title::sites::{
    INPUT_HASH_AT, INPUT_MAPPING_COUNT_AT, INPUT_VALUE_SIZE, MAPPING_LIVE_AT, MAPPING_SOURCES_AT,
    NO_SECOND_SOURCE, PAD_BUTTON_SOURCES, SOURCE_ENTRY_SIZE, SOURCE_GROUP_SIZE, SOURCE_RECORD_SIZE,
    SOURCE_RECORDS_AT, STICK_SOURCES,
};

use ravana_title::hooks::{
    CONTEXT_FRESH, KEYBOARD_BUTTONS, KEYBOARD_COMBOS, MAPPING_CONTEXT, MAPPING_RESULTS,
    MAPPING_STAMP, MAPPING_STATES, MAPPING_STATES_COUNT, MAPPING_STATES_ROOM,
};

use super::{Live, address, pointer};
use crate::native::Native;

/// What Ravana calls in the game's control system.
pub trait Engine {
    /// `size` bytes of the game's heap, on 8 bytes; 0 for none.
    fn allocate(&self, size: usize) -> usize;
    /// The record of `source` in the table of sources, made when missing:
    /// the base of its group and its place, its group times sixteen plus
    /// its place in the group.
    fn find(&self, source: u32) -> Option<(usize, u32)>;
    /// Adds `mapping` to `list`, one of the two lists of the record whose
    /// lists start at `record`.
    fn append(&self, record: usize, list: usize, mapping: usize);
    /// A plain mapping in `context` reading the set of sources at
    /// `sources`, of the input `id` names; 0 for none.
    fn make(&self, context: usize, sources: usize, id: [u8; 4]) -> usize;
    /// Makes `mapping` live or not.
    fn set_live(&self, mapping: usize, live: bool);
    /// Feeds the keyboard device's `source` `value` with `flags`, `state`
    /// holding its value before.
    fn feed(&self, state: &mut f32, source: u32, flags: u32, value: f32);
    /// Has the control system read the keyboard device.
    fn subscribe(&self);
    /// The devices the system's subscriptions name, as bytes: 0 the
    /// keyboard and mouse, 1 to 31 a pad.
    fn subscribed(&self) -> Option<[u8; 8]>;
    /// Takes the lock the system's tables change under.
    fn lock(&self);
    /// Gives it back.
    fn unlock(&self);
}

/// The hash of the name of the game's jump, whose mappings are live while
/// the player is on foot.
const JUMP: u32 = 0xD9D0_E1C0;

/// The hashes of the names of the inputs a made mapping is for, with the
/// action that feeds it: the next and the previous weapon, which the pad
/// has no mapping for.
const MADE_FOR: [(u32, Native); 2] = [
    (0xFD0F_0C2C, Native::NextWeapon),
    (0xCC10_75A7, Native::PreviousWeapon),
];

/// The hashes of the names of the inputs whose mappings are given a source
/// of the keyboard device as well, with the action that feeds it: a car's
/// and a boat's aim, whose button the brake or the weapon wheel reads too.
const PATCHED_FOR: [(u32, Native); 2] = [
    (0x6777_B840, Native::VehicleAim),
    (0x92F5_F01E, Native::VehicleAim),
];

/// How often, in frames of the game's input update, the mappings are looked
/// over: about twice a second.
const EVERY: u64 = 30;

/// The most sources a mapping's set is read for.
const MOST_SOURCES: u32 = 32;

/// The most mappings a source record's list is read for.
const MOST_LISTED: u32 = 4096;

/// The button flags a source going down is fed with.
const DOWN_FLAGS: u32 = 7;

/// The button flags a source going up is fed with.
const UP_FLAGS: u32 = 0xB;

/// The flags a source read beside a pad's button is fed with.
const COMBO_FLAGS: u32 = 3;

/// The highest number a pad's subscription names.
const LAST_PAD: u8 = 0x1F;

/// Bytes of a set of sources' head: a word of room, a word count, and a
/// pointer to the entries.
const SET_HEAD: usize = 0x10;

/// One source entry of a set: the source, a second held with it, a mode.
type Entry = (u32, u32, u32);

/// The kinds of mapping that read their sources as buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    /// A plain press.
    Plain,
    /// One in steps or past a threshold.
    Graded,
}

/// A mapping given a source of the keyboard device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Patch {
    /// The mapping.
    mapping: usize,
    /// Its set of sources now, Ravana's.
    set: usize,
    /// Its set before.
    before: usize,
    /// A plain mapping's states before: their pointer, room and count.
    states: Option<(usize, u32, u32)>,
}

/// A mapping Ravana made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Made {
    /// The mapping.
    mapping: usize,
    /// The action that feeds it.
    native: Native,
    /// The set of sources it was made reading.
    set: usize,
    /// Where the lists of its source's record start, once it is listed
    /// there.
    record: Option<usize>,
}

/// Which of an action's sources the game's mappings read: as a button, and
/// beside a pad's button.
const READ_NONE: [bool; 2] = [false; 2];

/// The bridge's state, kept between frames of the game's input update.
#[derive(Debug, Default)]
pub(super) struct Bridge {
    /// The mappings given a source of the keyboard device.
    patched: Vec<Patch>,
    /// The mappings made.
    made: Vec<Made>,
    /// The sources of each action the game's mappings read, by
    /// [`Native::index`].
    reads: [[bool; 2]; Native::ALL.len()],
    /// The value last fed to each action's sources.
    fed: [[f32; 2]; Native::ALL.len()],
    /// Whether the keyboard device is subscribed.
    subscribed: bool,
    /// Frames of the input update so far.
    frames: u64,
    /// Whether the records of the keyboard's sources were made.
    recorded: bool,
    /// Whether the mappings are looked over at the next frame.
    due: bool,
}

/// The bridge of the run.
static BRIDGE: Mutex<Option<Bridge>> = Mutex::new(None);

/// The button source of `native` on the keyboard device.
const fn button_of(native: Native) -> u32 {
    KEYBOARD_BUTTONS + native.slot()
}

/// The source of `native` on the keyboard device read beside a pad's
/// button.
const fn combo_of(native: Native) -> u32 {
    KEYBOARD_COMBOS + native.slot()
}

/// Whether `source` is one of the pad's sticks.
fn stick(source: u32) -> bool {
    STICK_SOURCES.contains(&source)
}

/// Whether `source` is one of the pad's buttons or sticks.
fn pad(source: u32) -> bool {
    (PAD_BUTTON_SOURCES..=STICK_SOURCES[3]).contains(&source)
}

/// The pointer at `at`, when it can point into the game's heap.
fn pointer_at(at: usize) -> Option<usize> {
    probe::read_u64(at)
        .filter(|value| pointer(*value, 4))
        .and_then(address)
}

/// Writes the word `value` at `at`.
fn put32(at: usize, value: u32) -> bool {
    ravana_sys::safe::write(at, &value.to_le_bytes())
}

/// Writes the pointer `value` at `at`.
fn put_pointer(at: usize, value: usize) -> bool {
    u64::try_from(value).is_ok_and(|value| ravana_sys::safe::write(at, &value.to_le_bytes()))
}

/// Whether the list starting at `list`, a word count at 4 and a pointer at
/// 8, holds `mapping`; a list that cannot be read counts as holding it, so
/// nothing is added to it.
fn listed(list: usize, mapping: usize) -> bool {
    let Some(count) = probe::read_u32(list + 4) else {
        return true;
    };
    if count == 0 {
        return false;
    }
    let Some(entries) = pointer_at(list + 8).filter(|_| count <= MOST_LISTED) else {
        return true;
    };
    (0..count).any(|place| {
        usize::try_from(place)
            .ok()
            .and_then(|place| probe::read_u64(entries + place * 8))
            .and_then(|found| usize::try_from(found).ok())
            .is_none_or(|found| found == mapping)
    })
}

/// Takes `mapping` out of the list starting at `list`, the last entry put in
/// its place; whether it was there.
fn unlist(list: usize, mapping: usize) -> bool {
    let (Some(count), Some(entries)) = (probe::read_u32(list + 4), pointer_at(list + 8)) else {
        return false;
    };
    if count == 0 || count > MOST_LISTED {
        return false;
    }
    let Ok(end) = usize::try_from(count - 1) else {
        return false;
    };
    let found = (0..=end).find(|place| {
        probe::read_u64(entries + place * 8).and_then(|found| usize::try_from(found).ok())
            == Some(mapping)
    });
    let Some(place) = found else {
        return false;
    };
    let moved = probe::read_u64(entries + end * 8).unwrap_or(0);
    ravana_sys::safe::write(entries + place * 8, &moved.to_le_bytes()) && put32(list + 4, count - 1)
}

/// The entries of the set of sources at `set`, when it holds one to
/// [`MOST_SOURCES`] and no more than its room.
fn entries_of(set: usize) -> Option<Vec<Entry>> {
    let room = probe::read_u32(set)?;
    let count = probe::read_u32(set + 4)?;
    let entries = pointer_at(set + 8)?;
    if count == 0 || count > MOST_SOURCES || count > room {
        return None;
    }
    (0..usize::try_from(count).ok()?)
        .map(|place| {
            let at = entries + place * SOURCE_ENTRY_SIZE;
            Some((
                probe::read_u32(at)?,
                probe::read_u32(at + 4)?,
                probe::read_u32(at + 8)?,
            ))
        })
        .collect()
}

/// Writes a set of sources holding `entries` at `set`, its entries after its
/// head.
fn write_set(set: usize, entries: &[Entry]) -> bool {
    let Ok(count) = u32::try_from(entries.len()) else {
        return false;
    };
    let mut bytes = Vec::with_capacity(SET_HEAD + entries.len() * SOURCE_ENTRY_SIZE);
    bytes.extend_from_slice(&count.to_le_bytes());
    bytes.extend_from_slice(&count.to_le_bytes());
    bytes.extend_from_slice(&u64::try_from(set + SET_HEAD).unwrap_or(0).to_le_bytes());
    for (source, second, mode) in entries {
        bytes.extend_from_slice(&source.to_le_bytes());
        bytes.extend_from_slice(&second.to_le_bytes());
        bytes.extend_from_slice(&mode.to_le_bytes());
    }
    ravana_sys::safe::write(set, &bytes)
}

impl Live {
    /// The kind of `mapping`, by its first pointer, among those that read
    /// their sources as buttons.
    fn class_of(&self, mapping: usize) -> Option<Class> {
        let table = usize::try_from(probe::read_u64(mapping)?)
            .ok()?
            .wrapping_sub(self.base);
        let [plain, steps, threshold] = self.sites.mapping_classes;
        if table == plain {
            Some(Class::Plain)
        } else if table == steps || table == threshold {
            Some(Class::Graded)
        } else {
            None
        }
    }

    /// The input number of the input named by `hash`, when the game has
    /// it.
    fn number_of(&self, hash: u32) -> Option<usize> {
        let (values, count) = self.inputs()?;
        (0..count).find(|input| {
            probe::read_u32(values + input * INPUT_VALUE_SIZE + INPUT_HASH_AT) == Some(hash)
        })
    }

    /// Whether a mapping of the jump is live, as on foot.
    fn jump_live(&self) -> bool {
        self.mappings_of(&[JUMP], false).is_some_and(|mappings| {
            mappings
                .iter()
                .any(|(_, mapping)| probe::read_u8(mapping + MAPPING_LIVE_AT) == Some(1))
        })
    }
}

impl Bridge {
    /// Where the lists of the record of `source` start, made when missing;
    /// the record's own source checked.
    fn record(engine: &impl Engine, source: u32) -> Option<usize> {
        let (groups, place) = engine.find(source)?;
        let group = usize::try_from(place >> 4).ok()?;
        let at = usize::try_from(place & 0xF).ok()?;
        let record =
            groups + group * SOURCE_GROUP_SIZE + SOURCE_RECORDS_AT + at * SOURCE_RECORD_SIZE;
        (probe::read_u32(record)? == source).then_some(record + 8)
    }

    /// Lists `mapping`, live, under the record of `added` in each list it
    /// is in under the records of the pad's sources of `entries`, as the
    /// game lists a live mapping under each source it reads.
    fn list_under(engine: &impl Engine, mapping: usize, entries: &[Entry], added: u32) {
        let Some(target) = Self::record(engine, added) else {
            return;
        };
        for (source, _, _) in entries.iter().filter(|(source, _, _)| pad(*source)) {
            let Some(record) = Self::record(engine, *source) else {
                continue;
            };
            for which in 0..2 {
                let (from, to) = (record + which * 0x10, target + which * 0x10);
                if listed(from, mapping) && !listed(to, mapping) {
                    engine.append(target, to, mapping);
                }
            }
        }
    }

    /// Gives the plain `mapping`, whose set of sources at `set` holds
    /// `entries`, the button source of `native` as well: its set and its
    /// states copied one longer, the source added at the end and its state
    /// fresh, and put in place states first; the patch, when made.
    fn patch_plain(
        engine: &impl Engine,
        mapping: usize,
        (set, entries): (usize, &[Entry]),
        native: Native,
    ) -> Option<Patch> {
        let button = button_of(native);
        let count = u32::try_from(entries.len()).ok()?;
        let states = pointer_at(mapping + MAPPING_STATES)?;
        let room = probe::read_u32(mapping + MAPPING_STATES_ROOM)?;
        let context = pointer_at(mapping + MAPPING_CONTEXT)?;
        if probe::read_u32(mapping + MAPPING_STATES_COUNT)? != count
            || probe::read_u32(mapping + MAPPING_RESULTS)? != count
        {
            return None;
        }
        let fresh = u64::from(probe::read_u32(context + CONTEXT_FRESH)?);
        let mode = entries
            .iter()
            .find(|(source, _, _)| *source >= PAD_BUTTON_SOURCES && !stick(*source))
            .map_or(0, |(_, _, mode)| *mode);
        let total = entries.len() + 1;
        let new_states = engine.allocate(total * 8);
        let new_set = engine.allocate(SET_HEAD + total * SOURCE_ENTRY_SIZE);
        if new_states == 0 || new_set == 0 {
            return None;
        }
        let mut copied = vec![0_u8; entries.len() * 8];
        let mut grown = entries.to_vec();
        grown.push((button, NO_SECOND_SOURCE, mode));
        let ready = ravana_sys::safe::read(states, &mut copied)
            && ravana_sys::safe::write(new_states, &copied)
            && ravana_sys::safe::write(new_states + entries.len() * 8, &fresh.to_le_bytes())
            && write_set(new_set, &grown);
        if !ready {
            return None;
        }
        fence(Ordering::Release);
        let placed = put_pointer(mapping + MAPPING_STATES, new_states)
            && put32(mapping + MAPPING_STATES_ROOM, count + 1)
            && put32(mapping + MAPPING_STATES_COUNT, count + 1);
        fence(Ordering::Release);
        (placed && put_pointer(mapping + MAPPING_SOURCES_AT, new_set)).then_some(Patch {
            mapping,
            set: new_set,
            before: set,
            states: Some((states, room, count)),
        })
    }

    /// Gives the graded `mapping`, whose set of sources at `set` holds
    /// `entries`, the combo source of `native` as the second source of each
    /// of its pad's buttons read alone, in a copy of its set put in place;
    /// the patch, when made.
    fn patch_graded(
        engine: &impl Engine,
        mapping: usize,
        (set, entries): (usize, &[Entry]),
        native: Native,
    ) -> Option<Patch> {
        let combo = combo_of(native);
        let mut changed = false;
        let paired: Vec<Entry> = entries
            .iter()
            .map(|&(source, second, mode)| {
                if second == NO_SECOND_SOURCE && pad(source) && !stick(source) {
                    changed = true;
                    (source, combo, mode)
                } else {
                    (source, second, mode)
                }
            })
            .collect();
        if !changed {
            return None;
        }
        let new_set = engine.allocate(SET_HEAD + entries.len() * SOURCE_ENTRY_SIZE);
        if new_set == 0 || !write_set(new_set, &paired) {
            return None;
        }
        fence(Ordering::Release);
        put_pointer(mapping + MAPPING_SOURCES_AT, new_set).then_some(Patch {
            mapping,
            set: new_set,
            before: set,
            states: None,
        })
    }

    /// Gives `mapping` a source of `native` on the keyboard device, unless
    /// it reads one already or is Ravana's as it is; a live mapping is
    /// listed under the source too.
    fn patch(&mut self, live: &Live, engine: &impl Engine, mapping: usize, native: Native) {
        let Some(set) = pointer_at(mapping + MAPPING_SOURCES_AT) else {
            return;
        };
        if self
            .patched
            .iter()
            .any(|patch| patch.mapping == mapping && patch.set == set)
        {
            return;
        }
        let (Some(class), Some(entries)) = (live.class_of(mapping), entries_of(set)) else {
            return;
        };
        let reads = &mut self.reads[native.index()];
        let (side, source) = match class {
            Class::Plain => (0, button_of(native)),
            Class::Graded => (1, combo_of(native)),
        };
        let theirs = entries
            .iter()
            .any(|(first, second, _)| *second == source || (side == 0 && *first == source));
        if theirs {
            reads[side] = true;
            return;
        }
        let made = match class {
            Class::Plain => Self::patch_plain(engine, mapping, (set, &entries), native),
            Class::Graded => Self::patch_graded(engine, mapping, (set, &entries), native),
        };
        let Some(patch) = made else {
            return;
        };
        reads[side] = true;
        self.patched.retain(|kept| kept.mapping != mapping);
        self.patched.push(patch);
        let live = probe::read_u8(mapping + MAPPING_LIVE_AT) == Some(1);
        if live {
            Self::list_under(engine, mapping, &entries, source);
        }
        let read: Vec<String> = entries
            .iter()
            .filter(|(first, _, _)| pad(*first))
            .map(|(first, second, _)| format!("{first:#x}+{second:#x}"))
            .collect();
        tracing::info!(target: "input", action = native.words(), source = format_args!("{source:#x}"), pad = ?read, live, "a mapping of the game's reads the keyboard device as well as the pad's sources it read");
    }

    /// Makes a mapping of the input named by `hash`, which has none, reading
    /// the button source of `native`, in the context of a mapping of the
    /// jump, a live one first.
    fn make(&mut self, live: &Live, engine: &impl Engine, hash: u32, native: Native) {
        let Some(number) = live.number_of(hash) else {
            return;
        };
        let Some((values, _)) = live.inputs() else {
            return;
        };
        if probe::read_u32(values + number * INPUT_VALUE_SIZE + INPUT_MAPPING_COUNT_AT) != Some(0) {
            return;
        }
        let jumps = live.mappings_of(&[JUMP], false).unwrap_or_default();
        let anchor = jumps
            .iter()
            .map(|(_, mapping)| *mapping)
            .filter(|mapping| pointer_at(mapping + MAPPING_CONTEXT).is_some())
            .max_by_key(|mapping| probe::read_u8(mapping + MAPPING_LIVE_AT) == Some(1));
        let Some(anchor) = anchor else {
            return;
        };
        let (Some(context), Some(stamp), Ok(number)) = (
            pointer_at(anchor + MAPPING_CONTEXT),
            probe::read_u8(anchor + MAPPING_STAMP),
            u16::try_from(number),
        ) else {
            return;
        };
        let set = engine.allocate(SET_HEAD + SOURCE_ENTRY_SIZE);
        if set == 0 || !write_set(set, &[(button_of(native), NO_SECOND_SOURCE, 0)]) {
            return;
        }
        let [low, high] = number.to_le_bytes();
        let mapping = engine.make(context, set, [low, high, stamp, 0]);
        if !u64::try_from(mapping).is_ok_and(|at| pointer(at, 4)) {
            return;
        }
        self.reads[native.index()][0] = true;
        self.made.push(Made {
            mapping,
            native,
            set,
            record: None,
        });
        tracing::info!(target: "input", action = native.words(), "the game's input has a mapping of the keyboard device made for it");
    }

    /// Looks the mappings over for the actions of `wanted`: the records of
    /// their sources made once, the mappings to patch given a source, and
    /// those to make made.
    fn scan(&mut self, live: &Live, engine: &impl Engine, wanted: u8) {
        if !self.recorded {
            for native in Native::ALL {
                let _ = Self::record(engine, button_of(native));
                let _ = Self::record(engine, combo_of(native));
            }
            self.recorded = true;
        }
        let patched: Vec<(u32, Native)> = PATCHED_FOR
            .into_iter()
            .filter(|(_, native)| wanted & native.bit() != 0)
            .collect();
        let hashes: Vec<u32> = patched.iter().map(|(hash, _)| *hash).collect();
        for (which, mapping) in live.mappings_of(&hashes, false).unwrap_or_default() {
            if let Some((_, native)) = patched.get(which) {
                self.patch(live, engine, mapping, *native);
            }
        }
        for (hash, native) in MADE_FOR {
            if wanted & native.bit() != 0 && self.made.iter().all(|made| made.native != native) {
                self.make(live, engine, hash, native);
            }
        }
    }

    /// Keeps the mappings made live while the jump's are, each listed under
    /// its source while live, where it is listed kept for the process's end.
    fn keep_made(&mut self, live: &Live, engine: &impl Engine) {
        if self.made.is_empty() {
            return;
        }
        let on_foot = live.jump_live();
        for made in &mut self.made {
            let now = probe::read_u8(made.mapping + MAPPING_LIVE_AT) == Some(1);
            if now != on_foot {
                engine.set_live(made.mapping, on_foot);
            }
            if on_foot && let Some(record) = Self::record(engine, button_of(made.native)) {
                if !listed(record, made.mapping) {
                    engine.append(record, record, made.mapping);
                }
                made.record = Some(record);
            }
        }
    }

    /// Has the control system read the keyboard device once a pad is
    /// subscribed; a subscription the game dropped is asked for again, and
    /// the mappings looked over once it holds.
    fn subscribe(&mut self, engine: &impl Engine) {
        let Some(devices) = engine.subscribed() else {
            return;
        };
        let pad = devices.iter().any(|device| (1..=LAST_PAD).contains(device));
        if pad && devices.contains(&0) {
            if !self.subscribed {
                self.subscribed = true;
                self.due = true;
                tracing::info!(target: "input", "the game reads its keyboard device beside the pad");
            }
            return;
        }
        if self.subscribed {
            self.subscribed = false;
            self.fed = [[0.0; 2]; Native::ALL.len()];
        }
        if pad {
            engine.subscribe();
        }
    }

    /// Feeds each action's sources the game's mappings read `down`'s value,
    /// where it changed since it was last fed.
    fn feed(&mut self, engine: &impl Engine, down: u8) {
        for native in Native::ALL {
            let value = if down & native.bit() != 0 { 1.0 } else { 0.0 };
            let index = native.index();
            for (side, source) in [button_of(native), combo_of(native)]
                .into_iter()
                .enumerate()
            {
                let fed = &mut self.fed[index][side];
                if !self.reads[index][side] || fed.to_bits() == f32::to_bits(value) {
                    continue;
                }
                let flags = match (side, value > 0.0) {
                    (0, true) => DOWN_FLAGS,
                    (0, false) => UP_FLAGS,
                    _ => COMBO_FLAGS,
                };
                let mut state = *fed;
                engine.feed(&mut state, source, flags, value);
                *fed = value;
            }
        }
    }

    /// One frame of the game's input update for the actions of `wanted`,
    /// the keys holding those of `down`, each a bit: the keyboard device
    /// subscribed, the mappings looked over now and then and the made ones
    /// kept, under the system's lock, and the device's sources fed.
    pub(super) fn frame(&mut self, live: &Live, engine: &impl Engine, wanted: u8, down: u8) {
        if wanted == 0 {
            return;
        }
        self.frames += 1;
        self.subscribe(engine);
        if !self.subscribed {
            return;
        }
        let due = std::mem::take(&mut self.due) || self.frames.is_multiple_of(EVERY);
        engine.lock();
        if due {
            self.scan(live, engine, wanted);
        }
        self.keep_made(live, engine);
        engine.unlock();
        self.feed(engine, down & wanted);
    }

    /// Puts back every change made, as the process ends, with guarded
    /// writes alone and no call into the game, whose control system may be
    /// gone by then: each mapping's set and states where they are still
    /// Ravana's, and each mapping made, while it still reads the set it was
    /// made with, let go and taken out of its source's lists. How many
    /// mappings were put back, and how many made ones let go.
    pub(super) fn undo(&mut self) -> (usize, usize) {
        let mut put_back = 0;
        for patch in self.patched.drain(..) {
            if pointer_at(patch.mapping + MAPPING_SOURCES_AT) != Some(patch.set) {
                continue;
            }
            let _ = put_pointer(patch.mapping + MAPPING_SOURCES_AT, patch.before);
            if let Some((states, room, count)) = patch.states {
                fence(Ordering::Release);
                let _ = put32(patch.mapping + MAPPING_STATES_COUNT, count)
                    && put32(patch.mapping + MAPPING_STATES_ROOM, room)
                    && put_pointer(patch.mapping + MAPPING_STATES, states);
            }
            put_back += 1;
        }
        let mut let_go = 0;
        for made in self.made.drain(..) {
            if pointer_at(made.mapping + MAPPING_SOURCES_AT) != Some(made.set) {
                continue;
            }
            let _ = ravana_sys::safe::write(made.mapping + MAPPING_LIVE_AT, &[0]);
            if let Some(record) = made.record {
                for which in 0..2 {
                    let _ = unlist(record + which * 0x10, made.mapping);
                }
            }
            let_go += 1;
        }
        self.reads = [READ_NONE; Native::ALL.len()];
        (put_back, let_go)
    }
}

/// One frame of the game's input update, for the game at `live` through
/// `engine`: the bridge of the run steps for the actions whose switches are
/// on, the keys holding those they hold.
pub(crate) fn frame(live: &Live, engine: &impl Engine) {
    let mut bridge = BRIDGE.lock().unwrap_or_else(PoisonError::into_inner);
    bridge.get_or_insert_with(Bridge::default).frame(
        live,
        engine,
        crate::native::wanted(),
        crate::native::down(),
    );
}

/// Puts back every change the bridge of the run made, as the process ends;
/// nothing while a frame of the game's input update holds the bridge, as a
/// thread stopped in one never lets it go.
pub(crate) fn undo() {
    let mut bridge = match BRIDGE.try_lock() {
        Ok(bridge) => bridge,
        Err(std::sync::TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => {
            tracing::warn!(target: "input", "the game's input update held the keyboard device's mappings at the end; they are left as they are");
            return;
        }
    };
    if let Some(bridge) = bridge.as_mut() {
        let (put_back, let_go) = bridge.undo();
        tracing::info!(target: "input", put_back, let_go, "the game's mappings for its keyboard device are put back");
    }
}

#[cfg(test)]
mod tests;
