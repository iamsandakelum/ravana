//! The camera's turn limit left to the stick (`RAVANA_MOUSE_TURN_FREE`, on
//! unless 0). Each frame the game's camera compares the turn asked of it
//! with a limit and, past it, eases round to it over frames
//! (`game_scarlett_master.exe+0x8752d4` jumps to the easing), which holds
//! back a quick turn of the mouse, one the stick never asks for. While the
//! mouse turned the camera in the last [`RECENT_FRAMES`] frames, Ravana's
//! code in place of that jump lets the turn through whole; otherwise the
//! jump is taken as before, so the stick turns the camera as it always
//! did. The jump and its target are checked before anything is written.
//! Build 1.0.2.1 only.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use ravana_core::switches::{Flag, Rule};
use ravana_sys::patch::{self, detour};

/// `0` leaves the camera's turn limit to every turn, the mouse's too.
static MOUSE_TURN_FREE: Flag = Flag::new("RAVANA_MOUSE_TURN_FREE", Rule::OnUnlessZero);

/// The camera's jump to the easing past its turn limit.
const SITE: usize = 0x87_52D4;

/// The jump at [`SITE`]: `ja` to the easing, 0x326 bytes after it.
const SITE_CODE: [u8; 6] = [0x0F, 0x87, 0x26, 0x03, 0x00, 0x00];

/// The frames after the mouse last turned the camera during which the
/// limit lets every turn through.
const RECENT_FRAMES: u32 = 15;

/// Whether the mouse turned the camera in the last [`RECENT_FRAMES`]
/// frames, the byte Ravana's code in place of the jump reads.
static MOUSE_TURNING: AtomicBool = AtomicBool::new(false);

/// The game's frame count when the mouse last turned the camera, plus one;
/// 0 for never.
static LAST_TURN: AtomicU32 = AtomicU32::new(0);

/// Whether the mouse turned the camera recently, at the game's frame
/// count `frame`, its last turn noted as `last` (the frame plus one, 0 for
/// never).
const fn recent(frame: u32, last: u32) -> bool {
    last != 0 && frame.wrapping_sub(last.wrapping_sub(1)) <= RECENT_FRAMES
}

/// Notes the camera's look input of the game's frame `frame`, `turns`
/// saying whether the mouse turned the camera in it: the byte the limit's
/// code reads follows.
pub(crate) fn looked(frame: Option<u32>, turns: bool) {
    let Some(frame) = frame else {
        MOUSE_TURNING.store(turns, Ordering::Relaxed);
        return;
    };
    if turns {
        LAST_TURN.store(frame.wrapping_add(1).max(1), Ordering::Relaxed);
    }
    MOUSE_TURNING.store(
        recent(frame, LAST_TURN.load(Ordering::Relaxed)),
        Ordering::Relaxed,
    );
}

/// The code in place of the jump, called from where it stood, reading the
/// byte at `turning` and jumping to `easing` as the jump did where the
/// byte is 0 and the turn is past the limit: the flags and `rax` kept
/// around the read; where the byte is set, or the turn is within the
/// limit, a return to the code after the call, the easing passed over.
fn code(turning: u64, easing: u64) -> Vec<u8> {
    let mut code = Vec::with_capacity(44);
    code.extend_from_slice(&[0x9C, 0x50, 0x48, 0xB8]);
    code.extend_from_slice(&turning.to_le_bytes());
    code.extend_from_slice(&[
        0x80, 0x38, 0x00, 0x75, 0x05, 0x58, 0x9D, 0x77, 0x04, 0xC3, 0x58, 0x9D, 0xC3, 0x48, 0x8D,
        0x64, 0x24, 0x08, 0xFF, 0x25, 0x00, 0x00, 0x00, 0x00,
    ]);
    code.extend_from_slice(&easing.to_le_bytes());
    code
}

/// The easing the jump at `site`, holding `jump`, goes to.
fn target(site: usize, jump: [u8; 6]) -> Option<usize> {
    let [_, _, a, b, c, d] = jump;
    let offset = isize::try_from(i32::from_le_bytes([a, b, c, d])).ok()?;
    (site + jump.len()).checked_add_signed(offset)
}

/// Puts Ravana's code in place of the camera's jump past its turn limit
/// in the image at `base` whose executable hashes to `build`, unless
/// `RAVANA_MOUSE_TURN_FREE=0`: the jump checked first, nothing written
/// where it differs. Called before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if build.and_then(ravana_title::hooks::hooks).is_none() {
        return;
    }
    if !MOUSE_TURN_FREE.on() {
        tracing::info!(target: "host", "the camera's turn limit holds back the mouse as the stick (RAVANA_MOUSE_TURN_FREE=0)");
        return;
    }
    let site = base + SITE;
    let Some(easing) = target(site, SITE_CODE) else {
        return;
    };
    let turning = MOUSE_TURNING.as_ptr() as u64;
    let easing = easing as u64;
    match unsafe { detour::call_stub(site, &SITE_CODE, &code(turning, easing)) } {
        Ok(()) => {}
        Err(patch::PatchError::Mismatch) => {
            tracing::warn!(target: "host", "the camera's turn limit differs from the known build's; it holds back the mouse as the stick (RAVANA_MOUSE_TURN_FREE)");
        }
        Err(error) => {
            tracing::warn!(target: "host", %error, "the camera's turn limit could not be taken; it holds back the mouse as the stick (RAVANA_MOUSE_TURN_FREE)");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{RECENT_FRAMES, SITE, SITE_CODE, code, recent, target};

    /// The jump goes to the easing 0x326 bytes after it, as the game's
    /// code lays it out.
    #[test]
    fn the_jump_goes_to_the_easing() {
        assert_eq!(target(SITE, SITE_CODE), Some(SITE + 6 + 0x326));
    }

    /// The mouse turning lets the turn through for fifteen frames after,
    /// across the frame count's wrap, and never before it turned.
    #[test]
    fn a_turn_is_recent_for_fifteen_frames() {
        assert!(!recent(100, 0));
        assert!(recent(100, 101));
        assert!(recent(100 + RECENT_FRAMES, 101));
        assert!(!recent(101 + RECENT_FRAMES, 101));
        assert!(recent(3, u32::MAX));
    }

    /// The code reads the byte, keeps the flags and `rax` around it, and
    /// lands each of its two short jumps where the description says: the
    /// byte set on the return that passes over the easing, the turn past
    /// the limit on the jump to the easing.
    #[test]
    fn the_code_is_laid_out_as_described() {
        let made = code(0x1122_3344_5566_7788, 0x0102_0304_0506_0708);
        assert_eq!(made.len(), 44);
        assert_eq!(&made[..4], &[0x9C, 0x50, 0x48, 0xB8]);
        assert_eq!(&made[4..12], &0x1122_3344_5566_7788_u64.to_le_bytes());
        assert_eq!(&made[12..15], &[0x80, 0x38, 0x00]);
        assert_eq!(made[15], 0x75);
        let byte_set = 17 + usize::from(made[16]);
        assert_eq!(&made[byte_set..byte_set + 3], &[0x58, 0x9D, 0xC3]);
        assert_eq!(&made[17..20], &[0x58, 0x9D, 0x77]);
        let past_limit = 21 + usize::from(made[20]);
        assert_eq!(made[21], 0xC3);
        assert_eq!(
            &made[past_limit..past_limit + 5],
            &[0x48, 0x8D, 0x64, 0x24, 0x08]
        );
        assert_eq!(
            &made[past_limit + 5..past_limit + 11],
            &[0xFF, 0x25, 0, 0, 0, 0]
        );
        assert_eq!(&made[36..], &0x0102_0304_0506_0708_u64.to_le_bytes());
    }

    /// Where `RAVANA_GAME_DIR` names the game's folder, its executable
    /// holds the jump at the address the code takes.
    #[test]
    fn the_games_executable_holds_the_jump() {
        let Some(game) = crate::tests::game_executable() else {
            return;
        };
        let rva = u32::try_from(SITE).unwrap();
        assert_eq!(
            crate::tests::image_bytes(&game, rva, SITE_CODE.len()),
            Some(SITE_CODE.to_vec())
        );
    }
}
