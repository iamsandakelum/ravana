//! The saved HDR calibration reaches the picture at the game's start,
//! unless `RAVANA_HDR_CALIBRATION=0`. The game loads its saved settings on
//! a thread of its own while its main thread runs the renderer's staged
//! init (`+0x1E777E0`), whose second stage registers the settings listener
//! (`+0x25F3140`) that takes the HDR display's peak and the two values
//! beside it from a settings block, and only as a change. A saved block
//! the settings manager's update (`+0xCAB420`) applies through its pending
//! apply (`+0x2246720`) before that stage has run so leaves the calibration
//! at the renderer's defaults until the player changes it in the menu.
//! Ravana's function takes the place of the update's call of the pending
//! apply (`+0xCAB468`) and holds the pending block back until the second
//! stage has returned, at most [`HOLD_LIMIT`]; the update's clear of the
//! pending flag after that call (`+0xCAB46D`) stores what the function
//! answers instead, so a held block stays pending for the next update and
//! the flag never drops while it waits. Only while the game is told HDR is
//! on (`RAVANA_HDR_ENABLED=1`): a held block holds every setting in it,
//! and with the game's picture in SDR the calibration reaches nothing.
//! Build 1.0.2.1 only: the call, the clear, the pending apply and the
//! init's start are checked first.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};
use ravana_sys::patch::{self, detour};

/// Whether a saved settings block waits for the renderer's listeners:
/// `RAVANA_HDR_CALIBRATION`, on unless 0.
static HDR_CALIBRATION: Flag = Flag::new("RAVANA_HDR_CALIBRATION", Rule::OnUnlessZero);

/// Whether the game is told HDR is on: `RAVANA_HDR_ENABLED`, off unless 1,
/// as the display's answer reads it.
static HDR_ENABLED: Flag = Flag::new("RAVANA_HDR_ENABLED", Rule::OnlyIfOne);

/// The update's call of the pending apply, the manager in `rcx`.
const CALL: usize = 0xCA_B468;

/// The bytes at [`CALL`].
const CALL_CODE: [u8; 5] = [0xE8, 0xB3, 0xB2, 0x59, 0x01];

/// The update's clear of the pending flag after the call:
/// `mov byte [rsi+0x2488], 0`.
const CLEAR: usize = 0xCA_B46D;

/// The bytes at [`CLEAR`].
const CLEAR_CODE: [u8; 7] = [0xC6, 0x86, 0x88, 0x24, 0x00, 0x00, 0x00];

/// The clear in its place: `mov byte [rsi+0x2488], al` and `nop`, the flag
/// left at what the function in the call's place answers.
const ANSWER_KEPT: [u8; 7] = [0x88, 0x86, 0x88, 0x24, 0x00, 0x00, 0x90];

/// The pending apply.
const PENDING: usize = 0x224_6720;

/// The pending apply whole: nothing while the restart flag is up, else the
/// pending block handed to the manager's apply.
const PENDING_CODE: [u8; 25] = [
    0x80, 0xB9, 0x8B, 0x24, 0x00, 0x00, 0x00, 0x74, 0x01, 0xC3, 0x48, 0x8D, 0x91, 0x40, 0x0F, 0x00,
    0x00, 0x45, 0x31, 0xC0, 0xE9, 0x07, 0xA5, 0xB2, 0xFF,
];

/// The renderer's staged init, the stage in `ecx`.
const INIT: usize = 0x1E7_77E0;

/// The init's first bytes: `push r14`, `push rsi`, `push rdi`, `push rbx`.
const INIT_START: [u8; 5] = [0x41, 0x56, 0x56, 0x57, 0x53];

/// The init's stage that registers the settings listeners.
const LISTENERS_STAGE: u32 = 2;

/// The pending block's offset in the manager.
const PENDING_BLOCK: usize = 0xF40;

/// The HDR display's peak's offset in a block, in nits.
const PEAK: usize = 0x484;

/// How long a pending block is held at most, from the first time it was
/// held: a run whose init never reaches the stage still gets its settings.
const HOLD_LIMIT: Duration = Duration::from_secs(20);

/// The init as it was.
static INIT_AT: AtomicUsize = AtomicUsize::new(0);

/// The pending apply.
static PENDING_AT: AtomicUsize = AtomicUsize::new(0);

/// Whether a block may be held: the call and the clear are both rewritten.
static HOLDING: AtomicBool = AtomicBool::new(false);

/// Whether the init's stage has returned, every listener registered.
static READY: AtomicBool = AtomicBool::new(false);

/// When a block was first held back.
static HELD_SINCE: OnceLock<Instant> = OnceLock::new();

/// Whether the apply of a held block was told.
static APPLIED_TOLD: AtomicBool = AtomicBool::new(false);

/// What the function in the call's place answers, the pending flag's
/// value after the update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Flagged {
    /// The block was handed to the pending apply.
    Applied = 0,
    /// The block waits.
    Held = 1,
}

/// Whether a block waits: before the listeners are `ready`, while it has
/// been held for less than [`HOLD_LIMIT`], `held` none before the first.
fn held(ready: bool, held: Option<Duration>) -> bool {
    !ready && held.is_none_or(|held| held < HOLD_LIMIT)
}

/// The HDR display's peak in the pending block of the manager at
/// `manager`; none where it cannot be read.
fn peak(manager: usize) -> Option<u32> {
    let mut bytes = [0_u8; 4];
    ravana_sys::safe::read(manager + PENDING_BLOCK + PEAK, &mut bytes)
        .then(|| u32::from_le_bytes(bytes))
}

/// In place of the update's call of the pending apply on the manager at
/// `manager`: the block held while the listeners are not registered, else
/// handed to the pending apply; what the pending flag is to hold.
extern "system" fn pending(manager: usize) -> u64 {
    let since = HELD_SINCE.get().map(Instant::elapsed);
    let ready = READY.load(Ordering::Acquire);
    if HOLDING.load(Ordering::Acquire) && held(ready, since) {
        if since.is_none() {
            let _ = HELD_SINCE.set(Instant::now());
            tracing::info!(target: "d3d12", peak = ?peak(manager), "a settings block waits for the renderer's init to register its settings listeners (RAVANA_HDR_CALIBRATION)");
        }
        return Flagged::Held as u64;
    }
    if since.is_some() && !APPLIED_TOLD.swap(true, Ordering::Relaxed) {
        tracing::info!(target: "d3d12", peak = ?peak(manager), listeners = ready, "the held settings block is applied (RAVANA_HDR_CALIBRATION)");
    }
    let apply = unsafe {
        std::mem::transmute::<usize, extern "system" fn(usize) -> u64>(
            PENDING_AT.load(Ordering::Acquire),
        )
    };
    let _ = apply(manager);
    Flagged::Applied as u64
}

/// In place of the renderer's init: the init as it was, the listeners
/// noted as registered once its stage returns.
extern "system" fn init(stage: u32) -> u64 {
    let original = unsafe {
        std::mem::transmute::<usize, extern "system" fn(u32) -> u64>(
            INIT_AT.load(Ordering::Acquire),
        )
    };
    let answer = original(stage);
    if stage == LISTENERS_STAGE && !READY.swap(true, Ordering::AcqRel) {
        tracing::info!(target: "d3d12", held = HELD_SINCE.get().is_some(), "the renderer's init has registered its settings listeners (RAVANA_HDR_CALIBRATION)");
    }
    answer
}

/// Holds a saved settings block for the renderer's listeners in the image
/// at `base`, whose executable hashes to `build`, while the game is told
/// HDR is on, unless `RAVANA_HDR_CALIBRATION=0`: every site checked
/// first, the game's code kept where one differs, said once. Called before
/// the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if !HDR_CALIBRATION.on() || !HDR_ENABLED.on() {
        return;
    }
    if build.and_then(ravana_title::hooks::hooks).is_none() {
        tracing::info!(target: "d3d12", "this build is unknown to Ravana; the saved HDR calibration applies as the game has it (RAVANA_HDR_CALIBRATION)");
        return;
    }
    let sites: [(usize, &[u8]); 4] = [
        (CALL, &CALL_CODE),
        (CLEAR, &CLEAR_CODE),
        (PENDING, &PENDING_CODE),
        (INIT, &INIT_START),
    ];
    if let Some((offset, _)) = sites
        .iter()
        .find(|(offset, code)| !patch::holds(base + offset, code))
    {
        tracing::warn!(target: "d3d12", at = format_args!("{offset:#x}"), "the game's settings update differs from the known build's; the saved HDR calibration applies as the game has it (RAVANA_HDR_CALIBRATION)");
        return;
    }
    PENDING_AT.store(base + PENDING, Ordering::Release);
    let hook = init as *const () as usize;
    if let Err(error) = unsafe { detour::detour(base + INIT, &INIT_START, &[], hook, &INIT_AT) } {
        tracing::warn!(target: "d3d12", %error, "the renderer's init could not be taken over; the saved HDR calibration applies as the game has it (RAVANA_HDR_CALIBRATION)");
        return;
    }
    let hook = pending as *const () as usize;
    if let Err(error) = unsafe { patch::retarget(base + CALL, base + PENDING, hook) } {
        tracing::warn!(target: "d3d12", %error, "the settings update's call could not be taken over; the saved HDR calibration applies as the game has it (RAVANA_HDR_CALIBRATION)");
        return;
    }
    match unsafe { detour::rewrite(base + CLEAR, &CLEAR_CODE, &ANSWER_KEPT) } {
        Ok(()) => {
            HOLDING.store(true, Ordering::Release);
            tracing::info!(target: "d3d12", "a saved settings block waits for the renderer's settings listeners (RAVANA_HDR_CALIBRATION)");
        }
        Err(error) => {
            tracing::warn!(target: "d3d12", %error, "the settings update's clear could not be rewritten; the saved HDR calibration applies as the game has it (RAVANA_HDR_CALIBRATION)");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{
        ANSWER_KEPT, CALL, CALL_CODE, CLEAR, CLEAR_CODE, Flagged, HOLD_LIMIT, INIT, INIT_START,
        PENDING, PENDING_BLOCK, PENDING_CODE, held,
    };

    /// The apply the pending apply jumps to, the manager's own.
    const APPLY: usize = 0x1D7_0C40;

    /// The address `code`'s last four bytes name, for `code` at `at`.
    fn named(code: &[u8], at: usize) -> usize {
        let displacement = i32::from_le_bytes(code[code.len() - 4..].try_into().unwrap());
        (at + code.len()).wrapping_add_signed(isize::try_from(displacement).unwrap())
    }

    /// A block waits until the listeners are registered, and for no more
    /// than the limit from its first hold.
    #[test]
    fn a_block_waits_for_the_listeners_within_the_limit() {
        assert!(held(false, None));
        assert!(held(false, Some(Duration::from_secs(5))));
        assert!(!held(false, Some(HOLD_LIMIT)));
        assert!(!held(true, None));
        assert!(!held(true, Some(Duration::from_secs(1))));
    }

    /// The call goes to the pending apply, which hands the pending block to
    /// the manager's apply; the clear and its stand-in write the same
    /// flag, the stand-in from `al`, the answer's low byte.
    #[test]
    fn the_sites_name_the_pending_apply_and_its_flag() {
        assert_eq!(named(&CALL_CODE, CALL), PENDING);
        assert_eq!(named(&PENDING_CODE, PENDING), APPLY);
        assert_eq!(
            usize::try_from(u32::from_le_bytes(PENDING_CODE[13..17].try_into().unwrap())).unwrap(),
            PENDING_BLOCK
        );
        assert_eq!(CALL + CALL_CODE.len(), CLEAR);
        assert_eq!(CLEAR_CODE[2..6], ANSWER_KEPT[2..6]);
        assert_eq!(ANSWER_KEPT[..2], [0x88, 0x86]);
        assert_eq!(ANSWER_KEPT[6], 0x90);
        assert_eq!(Flagged::Held as u8, 1);
        assert_eq!(Flagged::Applied as u8, 0);
    }

    /// Where `RAVANA_GAME_DIR` names the game's folder, its executable
    /// holds every site.
    #[test]
    fn the_games_executable_holds_the_updates_sites() {
        let Some(game) = crate::tests::game_executable() else {
            return;
        };
        for (offset, code) in [
            (CALL, CALL_CODE.as_slice()),
            (CLEAR, CLEAR_CODE.as_slice()),
            (PENDING, PENDING_CODE.as_slice()),
            (INIT, INIT_START.as_slice()),
        ] {
            assert_eq!(
                crate::tests::image_bytes(&game, u32::try_from(offset).unwrap(), code.len()),
                Some(code.to_vec()),
                "{offset:#x}"
            );
        }
    }
}
