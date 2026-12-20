//! Glass seen from under water keeps the scene behind it, unless
//! `RAVANA_GLASS_UNDER_WATER=0`. With the camera under water the game
//! draws its glass again after the water, through the pass set-up at
//! `+0x204CB0` with pass type 0xB and the flag asking for the quarter-size
//! copy of the scene, which the set-up binds for that pass; of the
//! set-up's five calls only that one passes the flag (`+0x1F8D6CC`). The
//! set-up then tests the pass type alone (`+0x205046`) and sends type 0xB
//! on to the bindings of its other glass pass (`+0x20533E`), which put the
//! game's default texture in place of the copy, so the glass darkens what
//! lies behind it by its alpha, to black where the alpha is 1. The test is
//! rewritten to read the flag too: with it set, the pass goes on as the
//! other passes given the copy do, through the plain bindings
//! (`+0x50D3910`), and the copy stays bound. Eight bytes stand for eight,
//! whole instructions no branch enters past the first, and they leave the
//! zero flag for the jump after them, as the test did. Build 1.0.2.1
//! only: the test and its jump are checked first.

use ravana_core::switches::{Flag, Rule};
use ravana_sys::patch::{self, detour};

/// Whether glass seen from under water keeps the scene behind it:
/// `RAVANA_GLASS_UNDER_WATER`, on unless 0.
static GLASS_UNDER_WATER: Flag = Flag::new("RAVANA_GLASS_UNDER_WATER", Rule::OnUnlessZero);

/// The set-up's test of the pass type.
const TEST: usize = 0x20_5046;

/// The bytes at [`TEST`]: `mov eax, esi`, `or eax, 0x20`, `cmp eax, 0x2b`,
/// equal for pass types 0xB and 0x2B.
const TEST_CODE: [u8; 8] = [0x89, 0xF0, 0x83, 0xC8, 0x20, 0x83, 0xF8, 0x2B];

/// The jump after the test, `je` to the bindings of the other glass pass,
/// 0x2EA bytes on.
const JUMP_CODE: [u8; 6] = [0x0F, 0x84, 0xEA, 0x02, 0x00, 0x00];

/// The test in its place: `lea eax, [rsi-0xb]`, `and al, 0xdf`,
/// `or al, dil`, zero for pass types 0xB and 0x2B when the flag's byte in
/// `dil` is clear; only `eax` and the flags change, as before, and the
/// code at either end of the jump writes `eax` before it reads it.
const FLAG_READ: [u8; 8] = [0x8D, 0x46, 0xF5, 0x24, 0xDF, 0x40, 0x08, 0xF8];

/// Rewrites the set-up's test in the image at `base`, whose executable
/// hashes to `build`, unless `RAVANA_GLASS_UNDER_WATER=0`: the test and
/// its jump checked first, the game's code kept where they differ, said
/// once. Called before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if !GLASS_UNDER_WATER.on() {
        return;
    }
    if build.and_then(ravana_title::hooks::hooks).is_none() {
        tracing::info!(target: "host", "this build is unknown to Ravana; glass seen from under water is drawn as the game draws it (RAVANA_GLASS_UNDER_WATER)");
        return;
    }
    if !patch::holds(base + TEST + TEST_CODE.len(), &JUMP_CODE) {
        tracing::warn!(target: "host", "the game's set-up of its glass passes differs from the known build's; glass seen from under water is drawn as the game draws it (RAVANA_GLASS_UNDER_WATER)");
        return;
    }
    match unsafe { detour::rewrite(base + TEST, &TEST_CODE, &FLAG_READ) } {
        Ok(()) => {
            tracing::info!(target: "host", "glass seen from under water keeps the copy of the scene behind it (RAVANA_GLASS_UNDER_WATER)");
        }
        Err(error) => {
            tracing::warn!(target: "host", %error, "the game's test of its glass passes could not be rewritten; glass seen from under water is drawn as the game draws it (RAVANA_GLASS_UNDER_WATER)");
        }
    }
}

#[cfg(test)]
mod tests {
    use ravana_sys::vm::{self, Placement};

    use super::{FLAG_READ, JUMP_CODE, TEST, TEST_CODE};

    /// The set-up's start, which every call names.
    const SET_UP: usize = 0x20_4CB0;

    /// Each call of the set-up with the code before it that passes its
    /// arguments: the pass type in `edx`, a byte in `r8`, the flag in `r9`
    /// and a byte on the stack, then the call.
    const CALLS: [(usize, &[u8]); 5] = [
        (
            0x20_4C8C,
            &[
                0xBA, 0x0C, 0x00, 0x00, 0x00, 0x45, 0x31, 0xC0, 0x45, 0x31, 0xC9, 0xC6, 0x44, 0x24,
                0x20, 0x00, 0xE8, 0x0F, 0x00, 0x00, 0x00,
            ],
        ),
        (
            0x1F8_D65C,
            &[
                0xBA, 0x0E, 0x00, 0x00, 0x00, 0x41, 0xB0, 0x01, 0x45, 0x31, 0xC9, 0xC6, 0x44, 0x24,
                0x20, 0x00, 0xE8, 0x3F, 0x76, 0x27, 0xFE,
            ],
        ),
        (
            0x1F8_D68C,
            &[
                0xBA, 0x0B, 0x00, 0x00, 0x00, 0x45, 0x31, 0xC0, 0x45, 0x31, 0xC9, 0xC6, 0x44, 0x24,
                0x20, 0x01, 0xE8, 0x0F, 0x76, 0x27, 0xFE,
            ],
        ),
        (
            0x1F8_D6BC,
            &[
                0xBA, 0x0B, 0x00, 0x00, 0x00, 0x45, 0x31, 0xC0, 0x41, 0xB1, 0x01, 0xC6, 0x44, 0x24,
                0x20, 0x01, 0xE8, 0xDF, 0x75, 0x27, 0xFE,
            ],
        ),
        (
            0x25C_F5BC,
            &[
                0xBA, 0x2B, 0x00, 0x00, 0x00, 0x45, 0x31, 0xC0, 0x45, 0x31, 0xC9, 0xC6, 0x44, 0x24,
                0x20, 0x00, 0xE8, 0xDF, 0x56, 0xC3, 0xFD,
            ],
        ),
    ];

    /// The code around a test, callable with the pass type and the flag's
    /// register: `push rsi`, `push rdi`, `mov esi, ecx`, `mov edi, edx`,
    /// the test, `sete al`, `pop rdi`, `pop rsi`, `ret`.
    fn around(test: [u8; 8]) -> Vec<u8> {
        let mut code = vec![0x56, 0x57, 0x89, 0xCE, 0x89, 0xD7];
        code.extend_from_slice(&test);
        code.extend_from_slice(&[0x0F, 0x94, 0xC0, 0x5F, 0x5E, 0xC3]);
        code
    }

    /// The pass types below 0x100 for which `test` takes the jump, the flag
    /// set or clear in the low byte of a register whose other bytes hold
    /// something else, as the set-up's callers leave them.
    fn jumping(test: [u8; 8], flag: bool) -> Vec<u32> {
        let code = around(test);
        let page = vm::allocate(None, 0x1000, 0x3000, 0x40, Placement::ANYWHERE).unwrap();
        let place = std::ptr::with_exposed_provenance_mut::<u8>(page);
        unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), place, code.len()) };
        let run = unsafe { std::mem::transmute::<usize, extern "system" fn(u32, u32) -> u8>(page) };
        let flag = 0xA5A5_A500 | u32::from(flag);
        let taken = (0..0x100).filter(|&pass| run(pass, flag) != 0).collect();
        let _ = unsafe { vm::free(page, 0, 0x8000) };
        taken
    }

    /// The game's test takes the jump for pass types 0xB and 0x2B whatever
    /// the flag; the rewritten one for the same types with the flag clear,
    /// and for none with it set.
    #[test]
    fn only_a_pass_given_the_copy_keeps_it() {
        assert_eq!(jumping(TEST_CODE, false), [0x0B, 0x2B]);
        assert_eq!(jumping(TEST_CODE, true), [0x0B, 0x2B]);
        assert_eq!(jumping(FLAG_READ, false), [0x0B, 0x2B]);
        assert_eq!(jumping(FLAG_READ, true), Vec::<u32>::new());
    }

    /// Where `RAVANA_GAME_DIR` names the game's folder, its executable
    /// holds the test and its jump, and the set-up's five calls pass the
    /// types 0xC, 0xE, 0xB, 0xB and 0x2B, the flag set in the fourth alone.
    #[test]
    fn the_games_executable_holds_the_test_and_its_calls() {
        let Some(game) = crate::tests::game_executable() else {
            return;
        };
        let test = [TEST_CODE.as_slice(), &JUMP_CODE].concat();
        assert_eq!(
            crate::tests::image_bytes(&game, u32::try_from(TEST).unwrap(), test.len()),
            Some(test)
        );
        for (offset, code) in CALLS {
            assert_eq!(
                crate::tests::image_bytes(&game, u32::try_from(offset).unwrap(), code.len()),
                Some(code.to_vec()),
                "{offset:#x}"
            );
            let displacement = i32::from_le_bytes(code[code.len() - 4..].try_into().unwrap());
            let named =
                (offset + code.len()).wrapping_add_signed(isize::try_from(displacement).unwrap());
            assert_eq!(named, SET_UP, "{offset:#x}");
        }
        let flagged: Vec<usize> = CALLS
            .iter()
            .filter(|(_, code)| code[8..11] == [0x41, 0xB1, 0x01])
            .map(|(offset, _)| *offset)
            .collect();
        assert_eq!(flagged, [0x1F8_D6BC]);
    }
}
