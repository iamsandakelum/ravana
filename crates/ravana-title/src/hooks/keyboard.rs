//! The game's control system as Ravana gives its inputs mappings on the
//! game's own keyboard device: the input update each frame, the functions
//! Ravana calls to have the system read that device, to give a mapping
//! another source or make one, and to feed the device's sources, the
//! globals they work on, and the fields of a mapping Ravana reads and
//! writes.

use super::Function;

/// One of the control system's functions Ravana calls, with its first
/// bytes, checked before any call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyboardCall {
    /// Its offset from the image's base.
    pub offset: usize,
    /// Its first bytes.
    pub start: &'static [u8],
}

/// The control system's functions Ravana calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyboardCalls {
    /// `subscribe(device)`: has the system read the device of that number,
    /// 0 the keyboard and mouse.
    pub subscribe: KeyboardCall,
    /// `lock(lock)`: takes the lock the system's tables change under.
    pub lock: KeyboardCall,
    /// `unlock(lock)`: gives it back.
    pub unlock: KeyboardCall,
    /// `allocate(alignment, size) -> address`: memory from the game's own
    /// heap, which its mappings free theirs to.
    pub allocate: KeyboardCall,
    /// `record(table, out, source)`: the record of a source in the table
    /// of sources, made when missing; `out`, [`RECORD_OUT`] bytes, gets its
    /// group's base at [`FOUND_GROUPS`] and its place at [`FOUND_PLACE`].
    pub record: KeyboardCall,
    /// `append(record, list, mapping)`: adds a mapping to one of a source
    /// record's two lists.
    pub append: KeyboardCall,
    /// `make(context, sources, id) -> mapping`: a plain mapping of the
    /// input an id names, in a context, reading a set of sources.
    pub make: KeyboardCall,
    /// `set_live(mapping, live)`: makes a mapping live or not.
    pub set_live: KeyboardCall,
    /// `set_source(device, state, source, flags, value)`: a source of a
    /// device takes a value; the fifth argument, a float, on the stack.
    pub set_source: KeyboardCall,
}

/// The control system of one build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyboardSites {
    /// `update()`: the input update, each frame on the game's input
    /// thread.
    pub update: Function,
    /// The functions Ravana calls.
    pub calls: KeyboardCalls,
    /// The lock the system's tables change under.
    pub lock: usize,
    /// The system's subscriptions: [`SUBSCRIPTIONS`] of
    /// [`SUBSCRIPTION_SIZE`] bytes, each naming its device by the byte at
    /// [`SUBSCRIPTION_DEVICE`]: 0 the keyboard and mouse, 1 to 31 a pad.
    pub subscriptions: usize,
    /// The keyboard and mouse device.
    pub keyboard: usize,
}

/// How many subscriptions the system keeps.
pub const SUBSCRIPTIONS: usize = 8;

/// Bytes per subscription.
pub const SUBSCRIPTION_SIZE: usize = 0x30;

/// Where a subscription names its device, a byte.
pub const SUBSCRIPTION_DEVICE: usize = 0x28;

/// Bytes the record function writes what it found into.
pub const RECORD_OUT: usize = 0x40;

/// Where it writes the base of the record's group, a pointer.
pub const FOUND_GROUPS: usize = 0x00;

/// Where it writes the record's place, a word: its group times sixteen,
/// plus its place in the group.
pub const FOUND_PLACE: usize = 0x0C;

/// Where a mapping keeps its context, a pointer, whose word at
/// [`CONTEXT_FRESH`] is the state a mapping's source starts in.
pub const MAPPING_CONTEXT: usize = 0x08;

/// See [`MAPPING_CONTEXT`].
pub const CONTEXT_FRESH: usize = 0x10;

/// Where a mapping keeps the stamp its id carries, a byte.
pub const MAPPING_STAMP: usize = 0x1A;

/// Where a plain mapping keeps how many results it keeps, a word, one for
/// each source.
pub const MAPPING_RESULTS: usize = 0x2C;

/// Where a plain mapping keeps the room of its sources' states, a word.
pub const MAPPING_STATES_ROOM: usize = 0x48;

/// Where it keeps how many states it has, a word, one for each source.
pub const MAPPING_STATES_COUNT: usize = 0x4C;

/// Where it keeps a pointer to them, eight bytes each.
pub const MAPPING_STATES: usize = 0x50;

/// The first of the keyboard device's sources Ravana's mappings read as a
/// button, one for each of its keyboard's actions.
pub const KEYBOARD_BUTTONS: u32 = 0x1020;

/// The first of the keyboard device's sources Ravana's mappings read
/// beside a pad's button, in steps or past a threshold.
pub const KEYBOARD_COMBOS: u32 = 0x2200;

/// Build 1.0.2.1's: the input update's two pushes and frame, and the
/// functions with their first bytes.
pub(super) const KEYBOARD_1_0_2_1: KeyboardSites = KeyboardSites {
    update: Function {
        offset: 0x223_2FF0,
        start: &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x48],
        moved: &[],
    },
    calls: KeyboardCalls {
        subscribe: KeyboardCall {
            offset: 0x41C_9310,
            start: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x80],
        },
        lock: KeyboardCall {
            offset: 0x4B40,
            start: &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57],
        },
        unlock: KeyboardCall {
            offset: 0x4D9_DAB0,
            start: &[0x48, 0x8B, 0x01, 0xFF, 0x49, 0x10],
        },
        allocate: KeyboardCall {
            offset: 0x4D9_C140,
            start: &[0x48, 0x89, 0xC8, 0x48, 0x89, 0xD1],
        },
        record: KeyboardCall {
            offset: 0x509_1FF0,
            start: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54],
        },
        append: KeyboardCall {
            offset: 0x1D_69D0,
            start: &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57],
        },
        make: KeyboardCall {
            offset: 0x140_5630,
            start: &[0x41, 0x56, 0x56, 0x57, 0x53, 0x48],
        },
        set_live: KeyboardCall {
            offset: 0x1D_6990,
            start: &[0x88, 0x51, 0x41, 0x8B, 0x41, 0x1C],
        },
        set_source: KeyboardCall {
            offset: 0xA7_5A50,
            start: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x70],
        },
    },
    lock: 0xAB7_7B98,
    subscriptions: 0xAB7_A0C0,
    keyboard: 0x9AB_1BC0,
};

impl KeyboardSites {
    /// Every function Ravana calls.
    const fn every_call(&self) -> [KeyboardCall; 9] {
        let calls = self.calls;
        [
            calls.subscribe,
            calls.lock,
            calls.unlock,
            calls.allocate,
            calls.record,
            calls.append,
            calls.make,
            calls.set_live,
            calls.set_source,
        ]
    }

    /// Checks the input update's start and every function Ravana calls in
    /// the image at `base` with `holds`, which says whether the bytes at an
    /// address are the ones given: the first that differs, as its offset
    /// from the base, or `None` when all are as expected.
    pub fn verify(&self, base: usize, holds: impl Fn(usize, &[u8]) -> bool) -> Option<usize> {
        [(self.update.offset, self.update.start)]
            .into_iter()
            .chain(
                self.every_call()
                    .into_iter()
                    .map(|call| (call.offset, call.start)),
            )
            .find(|&(offset, bytes)| !holds(base + offset, bytes))
            .map(|(offset, _)| offset)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        KEYBOARD_1_0_2_1, KEYBOARD_BUTTONS, KEYBOARD_COMBOS, MAPPING_RESULTS, MAPPING_STATES,
        MAPPING_STATES_COUNT, MAPPING_STATES_ROOM, SUBSCRIPTION_DEVICE, SUBSCRIPTION_SIZE,
    };

    /// The end of build 1.0.2.1's code and the start of its data, as
    /// offsets from the image's base.
    const CODE_END: usize = 0x5F4_1000;

    /// See [`CODE_END`].
    const DATA_START: usize = 0x67E_2000;

    /// The update and every function lie in the code, each its own, with
    /// starts a jump fits in or a call can be checked by; the globals lie
    /// in the data; a subscription's device byte lies inside it; a plain
    /// mapping's states keep apart from its results; the keyboard's
    /// sources lie below the pad's.
    #[test]
    fn the_control_system_lies_where_it_belongs() {
        let keyboard = KEYBOARD_1_0_2_1;
        assert!(keyboard.update.offset < CODE_END);
        assert!((5..=19).contains(&keyboard.update.start.len()));
        assert_eq!(keyboard.update.moved, &[] as &[usize]);
        let mut offsets = vec![keyboard.update.offset];
        for call in keyboard.every_call() {
            assert!(call.offset < CODE_END && call.start.len() >= 5);
            offsets.push(call.offset);
        }
        offsets.sort_unstable();
        offsets.dedup();
        assert_eq!(offsets.len(), 10);
        assert!(
            [keyboard.lock, keyboard.subscriptions, keyboard.keyboard]
                .iter()
                .all(|&at| at >= DATA_START)
        );
        const { assert!(SUBSCRIPTION_DEVICE < SUBSCRIPTION_SIZE) };
        const { assert!(MAPPING_RESULTS + 4 <= MAPPING_STATES_ROOM) };
        const { assert!(MAPPING_STATES_ROOM + 4 == MAPPING_STATES_COUNT) };
        const { assert!(MAPPING_STATES_COUNT + 4 == MAPPING_STATES) };
        const { assert!(KEYBOARD_BUTTONS < KEYBOARD_COMBOS && KEYBOARD_COMBOS < 0x3000) };
    }

    /// The check names the first part that differs: the update's start,
    /// then each function, none when all hold.
    #[test]
    fn the_check_names_what_differs() {
        let keyboard = KEYBOARD_1_0_2_1;
        let base = 0x1_4000_0000;
        assert_eq!(keyboard.verify(base, |_, _| true), None);
        assert_eq!(
            keyboard.verify(base, |_, _| false),
            Some(keyboard.update.offset)
        );
        let feed = keyboard.calls.set_source.offset;
        assert_eq!(keyboard.verify(base, |at, _| at != base + feed), Some(feed));
    }
}
