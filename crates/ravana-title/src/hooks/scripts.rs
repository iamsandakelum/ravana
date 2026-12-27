//! The script engine's call into a script's program, and two of the
//! functions its programs call, for a key that ends the player's life
//! (`RAVANA_DIE_KEY`): one gives the player's person, one sets an entity's
//! health. A program's call hands its function a context: the arguments'
//! cells, the results' cells and their counts; a handle of an entity takes
//! two cells.

use super::Function;

/// The engine's call into a program and the two functions programs call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScriptCalls {
    /// `call(thread, entry, count, arguments, results, room)`: runs a
    /// script thread's program from an entry, its arguments copied onto
    /// the thread's stack and its results copied out; six arguments, two
    /// on the stack. It makes the thread the current one for the run.
    pub call: Function,
    /// `player(context)`: the player's person, its handle written to the
    /// results' first two cells.
    pub player: Function,
    /// `health(context)`: sets the health of the entity whose handle lies
    /// in the first two cells to the third, the fourth and fifth naming who
    /// dealt it, two flags after; a person at 0 dies.
    pub health: Function,
}

impl ScriptCalls {
    /// The functions, each with its name for the log.
    pub fn functions(&self) -> [(&'static str, Function); 3] {
        [
            ("script call", self.call),
            ("the player's person", self.player),
            ("an entity's health", self.health),
        ]
    }

    /// Checks every function of the image at `base` with `holds`, which
    /// says whether the bytes at an address are the ones given: the first
    /// whose start differs, as its offset from the base, or `None` when
    /// all are as expected.
    pub fn verify(&self, base: usize, holds: impl Fn(usize, &[u8]) -> bool) -> Option<usize> {
        self.functions()
            .into_iter()
            .find(|(_, function)| !holds(base + function.offset, function.start))
            .map(|(_, function)| function.offset)
    }
}

/// Where the title's thread block keeps the script thread now running.
pub const SCRIPT_THREAD_NOW: usize = 0x1478;

/// Where the title's thread block keeps the id of the script now running.
pub const SCRIPT_ID_NOW: usize = 0xF38;

/// The title's thread block's byte that is set once the thread may run
/// scripts.
pub const SCRIPTS_READY: usize = 0xF48;

/// A script thread's pointer to its instance.
pub const THREAD_INSTANCE: usize = 0x8;

/// A script thread's count of calls into its program under way.
pub const THREAD_CALLS: usize = 0x60;

/// A script instance's id.
pub const INSTANCE_ID: usize = 0x348;

/// Build 1.0.2.1: the call's three pushes; the two functions' first
/// instructions through the test of the arguments' count.
pub(super) const SCRIPT_CALLS_1_0_2_1: ScriptCalls = ScriptCalls {
    call: Function {
        offset: 0x3DE_1F10,
        start: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54],
        moved: &[],
    },
    player: Function {
        offset: 0x450_4480,
        start: &[
            0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x83, 0x79, 0x10, 0x00, 0x48, 0x89, 0xCE,
        ],
        moved: &[],
    },
    health: Function {
        offset: 0x3C1_3BE0,
        start: &[
            0x56, 0x57, 0x48, 0x83, 0xEC, 0x58, 0x83, 0x79, 0x10, 0x00, 0x48, 0x89, 0xCE,
        ],
        moved: &[],
    },
};
