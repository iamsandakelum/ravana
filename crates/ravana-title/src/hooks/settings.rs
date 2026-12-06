//! The game's settings manager, through which every block of graphics
//! settings reaches the game, and the way it takes a changed block while
//! the game runs; where a block keeps the fields that pick its ray
//! tracing, and the game's other settings Ravana can set; and the globals
//! that tell which of its own lighting runs.

use super::Function;
use super::game_settings::{GAME_SETTINGS_1_0_2_1, GameSetting};

/// The size of a settings block.
pub const BLOCK_SIZE: usize = 0x6F8;

/// The game's lowest quality level, low: its quality enum is low 0,
/// medium 1, high 2 and ultra 3.
pub const LOWEST_QUALITY: i32 = 0;

/// The settings manager.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettingsManager {
    /// `apply(manager, block, flag)`: copies a block of [`BLOCK_SIZE`]
    /// bytes over the manager's current one and applies it; the only
    /// writer of the current block, for the boot preset, the pending block
    /// and the one waiting for a restart.
    pub apply: Function,
    /// `update(manager)`: commits the pending block through `apply` when
    /// its flag is set.
    pub update: Function,
    /// `needs_update(manager) -> bool`: whether a block waits.
    pub needs_update: Function,
    /// The current block's offset in the manager.
    pub current: usize,
    /// Where a block keeps its ray tracing fields.
    pub fields: RayFields,
    /// The game's other settings Ravana can set in a block.
    pub offered: &'static [GameSetting],
    /// The globals that tell which lighting runs.
    pub gates: LightGates,
    /// How the manager takes a changed block while the game runs.
    pub live: LiveChanges,
}

/// How the settings manager takes a changed block while the game runs, as
/// the game's own menu pages hand one over: a copy of the current block,
/// the field changed, given to the manager's set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveChanges {
    /// `set(manager, block) -> bool`: nothing when the block equals the
    /// current one; else a copy waits as the pending block, which the
    /// update commits through `apply` in the same frame, or, when a field
    /// the game makes its renderer again for differs, as the block waiting
    /// for the frame reset it asks for. True when it took a change.
    pub set: Function,
    /// The manager's vtable slot holding the set, a byte offset.
    pub slot: usize,
    /// The pending block's offset in the manager: a whole block, which the
    /// set copies a change into, field by field, and the update applies.
    pub pending: usize,
    /// The pending flag's offset in the manager, a byte: 1 while the
    /// pending block waits for the update, which clears it.
    pub pending_flag: usize,
    /// The offset in the manager of the block waiting for a frame reset: a
    /// whole block, which the set copies a change into and the frame
    /// reset's commit applies.
    pub restart: usize,
    /// The restart flag's offset in the manager, a byte: set to 1 by the
    /// set alone, and while it is 1 the update commits nothing; the frame
    /// reset's commit clears it and the pending flag.
    pub restart_flag: usize,
    /// Code of the build that names those offsets and slot, each as its
    /// offset from the image's base and its bytes.
    pub uses: &'static [(usize, &'static [u8])],
}

/// Where a settings block keeps the fields that pick its ray tracing, as
/// offsets in the block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RayFields {
    /// The ray-traced sun shadows' quality, four bytes.
    pub sun_shadows: usize,
    /// The ray-traced shadows of local lights' quality, four bytes.
    pub local_shadows: usize,
    /// Whether distant lights cast ray-traced shadows, a byte.
    pub distant_shadows: usize,
    /// Whether moving objects cast ray-traced shadows, a byte.
    pub moving_shadows: usize,
    /// The ray-tracing structures' quality, four bytes.
    pub structures: usize,
    /// The global illumination's quality, four bytes.
    pub illumination: usize,
    /// The reflections' quality, four bytes.
    pub reflections: usize,
}

/// The globals that tell which of the game's own lighting runs, as offsets
/// from the image's base.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LightGates {
    /// A byte the probe lighting's passes run while it is 1: 0 while the
    /// startup state is 1, else the lighting phase's own switch.
    pub probes: usize,
    /// A word the probe lighting's passes test beside it.
    pub probe_word: usize,
    /// The startup state, a word: 0, 1 or 2.
    pub state: usize,
}

/// Build 1.0.2.1.
pub(super) const SETTINGS_1_0_2_1: SettingsManager = SettingsManager {
    apply: Function {
        offset: 0x1D7_0C40,
        start: &[
            0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53,
        ],
        moved: &[],
    },
    update: Function {
        offset: 0xCA_B420,
        start: &[0x56, 0x48, 0x83, 0xEC, 0x20],
        moved: &[],
    },
    needs_update: Function {
        offset: 0x4F_6C90,
        start: &[0x8B, 0x91, 0x40, 0x08, 0x00, 0x00, 0xB0, 0x01],
        moved: &[],
    },
    current: 0x848,
    fields: RayFields {
        sun_shadows: 0x588,
        local_shadows: 0x58C,
        distant_shadows: 0x590,
        moving_shadows: 0x591,
        structures: 0x4F8,
        illumination: 0x4A8,
        reflections: 0x4C4,
    },
    offered: GAME_SETTINGS_1_0_2_1,
    gates: LightGates {
        probes: 0x876_D283,
        probe_word: 0x876_E0E0,
        state: 0x765_8340,
    },
    live: LiveChanges {
        set: Function {
            offset: 0x224_4BF0,
            start: &[
                0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x89, 0xCE,
            ],
            moved: &[],
        },
        slot: 0x40,
        pending: 0xF40,
        pending_flag: 0x2488,
        restart: 0x1638,
        restart_flag: 0x248B,
        uses: &[
            (0x224_27F0, &[0xE9, 0xFB, 0x23, 0x00, 0x00]),
            (0x4F_6CB7, &[0x80, 0xB9, 0x88, 0x24, 0x00, 0x00, 0x00]),
            (0xCA_B44D, &[0x80, 0xBE, 0x88, 0x24, 0x00, 0x00, 0x01]),
            (0x224_4C28, &[0x48, 0x8D, 0x8E, 0x40, 0x0F, 0x00, 0x00]),
            (0x224_4C37, &[0xC6, 0x86, 0x88, 0x24, 0x00, 0x00, 0x01]),
            (0x224_4C40, &[0xC6, 0x86, 0x8B, 0x24, 0x00, 0x00, 0x01]),
            (0x224_4C47, &[0x48, 0x81, 0xC6, 0x38, 0x16, 0x00, 0x00]),
            (0x224_6720, &[0x80, 0xB9, 0x8B, 0x24, 0x00, 0x00, 0x00]),
            (0x224_672A, &[0x48, 0x8D, 0x91, 0x40, 0x0F, 0x00, 0x00]),
            (0x224_29D6, &[0x80, 0xB9, 0x8B, 0x24, 0x00, 0x00, 0x01]),
            (0x224_29DF, &[0x48, 0x8D, 0x91, 0x38, 0x16, 0x00, 0x00]),
        ],
    },
};

impl SettingsManager {
    /// The manager's functions, each with its name for the log.
    pub fn functions(&self) -> [(&'static str, Function); 3] {
        [
            ("settings apply", self.apply),
            ("settings update", self.update),
            ("settings check", self.needs_update),
        ]
    }

    /// Checks every function of the image at `base` with `holds`: the first
    /// whose start differs, as its offset from the base, or `None` when all
    /// are as expected.
    pub fn verify(&self, base: usize, holds: impl Fn(usize, &[u8]) -> bool) -> Option<usize> {
        self.functions()
            .into_iter()
            .find(|(_, function)| !holds(base + function.offset, function.start))
            .map(|(_, function)| function.offset)
    }
}

impl LiveChanges {
    /// Checks the set's start and every use of the offsets in the image at
    /// `base` with `holds`: the first that differs, as its offset from the
    /// base, or `None` when all are as expected.
    pub fn verify(&self, base: usize, holds: impl Fn(usize, &[u8]) -> bool) -> Option<usize> {
        std::iter::once((self.set.offset, self.set.start))
            .chain(self.uses.iter().copied())
            .find(|&(offset, bytes)| !holds(base + offset, bytes))
            .map(|(offset, _)| offset)
    }
}

impl RayFields {
    /// Every field with its width in bytes: the four-byte qualities, then
    /// the one-byte switches.
    pub fn all(&self) -> [(usize, usize); 7] {
        [
            (self.sun_shadows, 4),
            (self.local_shadows, 4),
            (self.structures, 4),
            (self.illumination, 4),
            (self.reflections, 4),
            (self.distant_shadows, 1),
            (self.moving_shadows, 1),
        ]
    }
}
