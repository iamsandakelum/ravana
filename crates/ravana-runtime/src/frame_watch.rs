//! The game's frame watch, passed over (`RAVANA_FRAME_WATCH_PASS`, on
//! unless 0). Each frame, once a count it keeps reaches three, the game
//! gathers a list of its own and checks each of its items; where none
//! passes and either of two of its settings asks for it, it stops at a
//! breakpoint (`game_scarlett_master.exe+0x2279daa`) followed by a jump back
//! into its frame: a debugger's break and nothing more. With no debugger
//! on the PC, Windows ends the process there. Ravana's fault handler
//! passes over that breakpoint alone, its code and the watch's count test
//! checked before anything is taken, and the game goes on with its frame;
//! the log tells the first pass and how many there were. Build 1.0.2.1
//! only.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use ravana_core::switches::{Flag, Rule};
use ravana_sys::patch;
use windows::Win32::System::Diagnostics::Debug::CONTEXT;

/// `0` leaves the game's frame watch stopping at its breakpoint.
static FRAME_WATCH_PASS: Flag = Flag::new("RAVANA_FRAME_WATCH_PASS", Rule::OnUnlessZero);

/// The watch's breakpoint.
const STOP: usize = 0x227_9DAA;

/// Where the watch's last tests and its breakpoint begin: the first
/// setting compared, the jump to the breakpoint, the second setting's
/// test, the jump past the breakpoint, the breakpoint and the jump back.
const STOP_CODE_AT: usize = 0x227_9DA1;

/// The code from [`STOP_CODE_AT`].
const STOP_CODE: [u8; 12] = [
    0x3C, 0x01, 0x77, 0x05, 0xF6, 0xC3, 0x01, 0x74, 0x97, 0xCC, 0xEB, 0x94,
];

/// The watch's test of its count, three or more.
const LIMIT_AT: usize = 0x227_9B74;

/// The code at [`LIMIT_AT`]: `cmp ecx, 3` and the jump past the watch.
const LIMIT_CODE: [u8; 9] = [0x83, 0xF9, 0x03, 0x0F, 0x82, 0xC4, 0x01, 0x00, 0x00];

/// The breakpoint's address once its code is checked; 0 before or where
/// the watch is not passed over.
static STOP_AT: AtomicUsize = AtomicUsize::new(0);

/// The breakpoints passed over.
static PASSED: AtomicU64 = AtomicU64::new(0);

/// Resume at the context's instruction pointer.
const CONTINUE_EXECUTION: i32 = -1;

/// Keep searching for a handler.
const CONTINUE_SEARCH: i32 = 0;

/// Notes the watch's breakpoint in the image at `base` whose executable
/// hashes to `build`, unless `RAVANA_FRAME_WATCH_PASS=0`, where its code
/// and the watch's test are the known build's. Called before the game
/// runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if build.and_then(ravana_title::hooks::hooks).is_none() {
        return;
    }
    if !FRAME_WATCH_PASS.on() {
        tracing::info!(target: "host", "the game's frame watch stops at its breakpoint (RAVANA_FRAME_WATCH_PASS=0)");
        return;
    }
    if !patch::holds(base + STOP_CODE_AT, &STOP_CODE) || !patch::holds(base + LIMIT_AT, &LIMIT_CODE)
    {
        tracing::warn!(target: "host", "the game's frame watch differs from the known build's; its breakpoint is left to it (RAVANA_FRAME_WATCH_PASS)");
        return;
    }
    STOP_AT.store(base + STOP, Ordering::Release);
}

/// The new instruction pointer for a breakpoint at `address` with the
/// instruction pointer `rip`, where `stop` is the watch's breakpoint: past
/// it where both are there; none for any other.
const fn passed_over(stop: usize, address: usize, rip: u64) -> Option<u64> {
    if stop == 0 || address != stop || rip != address as u64 {
        return None;
    }
    Some(rip + 1)
}

/// Answers the breakpoint at `address` of the thread whose registers are
/// `context`: past it where it is the watch's, counted and the first
/// told; else left to other handlers.
pub(crate) fn pass(context: &mut CONTEXT, address: u64) -> i32 {
    let Ok(address) = usize::try_from(address) else {
        return CONTINUE_SEARCH;
    };
    match passed_over(STOP_AT.load(Ordering::Acquire), address, context.Rip) {
        Some(next) => {
            context.Rip = next;
            if PASSED.fetch_add(1, Ordering::Relaxed) == 0 {
                tracing::warn!(target: "host", "the game's frame watch stopped at its breakpoint, passed over so the game goes on with its frame (RAVANA_FRAME_WATCH_PASS)");
            }
            CONTINUE_EXECUTION
        }
        None => CONTINUE_SEARCH,
    }
}

/// Tells, with the line on the process's memory, the watch's breakpoints
/// passed over since the start, once there was one.
pub(crate) fn tell() {
    let passed = PASSED.load(Ordering::Relaxed);
    if passed > 0 {
        tracing::info!(target: "host", passed, "the game's frame watch breakpoints passed over since the start (RAVANA_FRAME_WATCH_PASS)");
    }
}

#[cfg(test)]
mod tests {
    use super::{LIMIT_AT, LIMIT_CODE, STOP, STOP_CODE, STOP_CODE_AT, passed_over};

    /// Only the watch's breakpoint, with the thread stopped at it, is
    /// passed over, by its one byte; any other breakpoint, or none noted,
    /// is left.
    #[test]
    fn only_the_watchs_breakpoint_is_passed_over() {
        let stop = 0x1_4227_9DAA;
        assert_eq!(passed_over(stop, stop, stop as u64), Some(stop as u64 + 1));
        assert_eq!(passed_over(stop, stop + 4, stop as u64 + 4), None);
        assert_eq!(passed_over(stop, stop, stop as u64 + 1), None);
        assert_eq!(passed_over(0, stop, stop as u64), None);
    }

    /// Where `RAVANA_GAME_DIR` names the game's folder, its executable
    /// holds the watch's count test and its last tests, the breakpoint
    /// among them at the address passed over.
    #[test]
    fn the_games_executable_holds_the_watch() {
        let Some(game) = crate::tests::game_executable() else {
            return;
        };
        let rva = |at: usize| u32::try_from(at).unwrap();
        assert_eq!(
            crate::tests::image_bytes(&game, rva(STOP_CODE_AT), STOP_CODE.len()),
            Some(STOP_CODE.to_vec())
        );
        assert_eq!(
            crate::tests::image_bytes(&game, rva(LIMIT_AT), LIMIT_CODE.len()),
            Some(LIMIT_CODE.to_vec())
        );
        assert_eq!(
            crate::tests::image_bytes(&game, rva(STOP), 1),
            Some(vec![0xCC])
        );
    }
}
