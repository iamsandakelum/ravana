//! The depth of field and the heat haze the player leaves out
//! (`RAVANA_DEPTH_OF_FIELD=0`, `RAVANA_HEAT_HAZE=0`, which the launcher
//! sets from `[graphics]`) are skipped by the game itself, so their passes
//! no longer run and their time on the card is saved. The translator still
//! leaves them out of the shaders that draw them, as it did; that alone
//! hides them where the game's code here differs.
//!
//! The heat haze: one predicate of the game's (`+0xAA1290`) tells both the
//! render phases' choice of the haze pass (`+0x17BD8B4`) and the flag the
//! composites read (`+0xAA1241`) whether the view has haze. Ravana's
//! function takes its place and answers no while the haze is left out,
//! read at each call, else asks the game's: the pass is skipped and the
//! composites take no haze.
//!
//! The depth of field: its state's mode is stored every frame at one
//! place (`+0x5745131`), which is left out; the mode stays 0, as the state
//! is made with it (`+0x5744F20`), and every reader of it, the render
//! phases' test of the pass (`+0x17BE491`) among them, finds the depth of
//! field off. Fixed for the run.
//!
//! Neither changes while the game runs: the switches are read at start.
//! Build 1.0.2.1 only: each place is checked first, and the game's code
//! is kept where one differs, said once.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use ravana_core::switches::Text;
use ravana_sys::patch::{self, detour};

/// `RAVANA_DEPTH_OF_FIELD`: `0` leaves the depth of field out.
static DEPTH_OF_FIELD: Text = Text::new("RAVANA_DEPTH_OF_FIELD");

/// `RAVANA_HEAT_HAZE`: `0` leaves the heat haze out.
static HEAT_HAZE: Text = Text::new("RAVANA_HEAT_HAZE");

/// The predicate whether a view has heat haze, the view's settings in
/// `rcx`, its answer in `al`.
const HAZE: usize = 0xAA_1290;

/// The predicate's first bytes: `push rsi`, `sub rsp, 0x20`.
const HAZE_START: [u8; 5] = [0x56, 0x48, 0x83, 0xEC, 0x20];

/// The composites' flag asked of the predicate: the call, `movzx eax, al`
/// and the store into their constants.
const HAZE_FLAG: usize = 0xAA_1241;

/// The bytes at [`HAZE_FLAG`].
const HAZE_FLAG_CODE: [u8; 14] = [
    0xE8, 0x4A, 0x00, 0x00, 0x00, 0x0F, 0xB6, 0xC0, 0x89, 0x86, 0xBC, 0x00, 0x00, 0x00,
];

/// The render phases' ask of the predicate: the call and `mov esi, eax`.
const HAZE_ASKED: usize = 0x17B_D8B4;

/// The bytes at [`HAZE_ASKED`].
const HAZE_ASKED_CODE: [u8; 7] = [0xE8, 0xD7, 0x39, 0x2E, 0xFF, 0x89, 0xC6];

/// The render phases' skip of the haze pass on its answer:
/// `test sil, sil` and `je` past it.
const HAZE_PASS: usize = 0x17B_DEA4;

/// The bytes at [`HAZE_PASS`].
const HAZE_PASS_CODE: [u8; 9] = [0x40, 0x84, 0xF6, 0x0F, 0x84, 0x0F, 0x01, 0x00, 0x00];

/// The depth of field's mode stored: `mov eax, [rsi+0xa4]`, from
/// [`MODE_STORE`] `mov [rsi+0x1b8], eax`, then `mov byte [rsi+0xa0], 1`.
const MODE: usize = 0x574_512B;

/// The bytes at [`MODE`].
const MODE_CODE: [u8; 19] = [
    0x8B, 0x86, 0xA4, 0x00, 0x00, 0x00, 0x89, 0x86, 0xB8, 0x01, 0x00, 0x00, 0xC6, 0x86, 0xA0, 0x00,
    0x00, 0x00, 0x01,
];

/// Where in [`MODE_CODE`] the store starts.
const MODE_STORE: usize = 6;

/// The store's bytes.
const STORE: usize = 6;

/// `nop word [rax+rax]`, six bytes, in the store's place.
const NO_STORE: [u8; 6] = [0x66, 0x0F, 0x1F, 0x44, 0x00, 0x00];

/// The state made with the mode 0: `xor eax, eax`, `lea rcx, [rsi+0x280]`
/// and `mov [rsi+0x1b8], eax`.
const MADE: usize = 0x574_4F17;

/// The bytes at [`MADE`].
const MADE_CODE: [u8; 15] = [
    0x31, 0xC0, 0x48, 0x8D, 0x8E, 0x80, 0x02, 0x00, 0x00, 0x89, 0x86, 0xB8, 0x01, 0x00, 0x00,
];

/// The render phases' test of the depth of field pass: the mode read into
/// `ecx`, the call of the test that it is not 0, and `je` past the pass.
const MODE_PASS: usize = 0x17B_E491;

/// The bytes at [`MODE_PASS`].
const MODE_PASS_CODE: [u8; 19] = [
    0x8B, 0x8E, 0xB8, 0x01, 0x00, 0x00, 0xE8, 0xD4, 0x7C, 0x84, 0xFE, 0x84, 0xC0, 0x0F, 0x84, 0x85,
    0x00, 0x00, 0x00,
];

/// The test that a mode is not 0: `test ecx, ecx`, `setne al`, `ret`.
const MODE_TEST: usize = 0x6170;

/// The bytes at [`MODE_TEST`].
const MODE_TEST_CODE: [u8; 6] = [0x85, 0xC9, 0x0F, 0x95, 0xC0, 0xC3];

/// The predicate as it was.
static HAZE_AT: AtomicUsize = AtomicUsize::new(0);

/// Whether the heat haze is left out, read at each call of the predicate.
static HAZE_LEFT_OUT: AtomicBool = AtomicBool::new(false);

/// Whether `text`, a switch's, leaves its effect out: `0`, spaces around
/// it ignored, as the translator reads it.
fn left_out(text: Option<&str>) -> bool {
    text.map(str::trim) == Some("0")
}

/// In place of the predicate: no while the heat haze is left out, else
/// the game's answer for the view's settings at `view`.
extern "system" fn haze(view: usize) -> u64 {
    if HAZE_LEFT_OUT.load(Ordering::Relaxed) {
        return 0;
    }
    let predicate = unsafe {
        std::mem::transmute::<usize, extern "system" fn(usize) -> u64>(
            HAZE_AT.load(Ordering::Acquire),
        )
    };
    predicate(view)
}

/// The first of `sites` whose bytes differ in the image at `base`, as its
/// offset.
fn differs(base: usize, sites: &[(usize, &[u8])]) -> Option<usize> {
    sites
        .iter()
        .find(|(offset, code)| !patch::holds(base + offset, code))
        .map(|(offset, _)| *offset)
}

/// Has the game skip the heat haze in the image at `base`: the predicate
/// taken over, its answer no from here on.
fn skip_haze(base: usize) {
    let sites: [(usize, &[u8]); 4] = [
        (HAZE, &HAZE_START),
        (HAZE_FLAG, &HAZE_FLAG_CODE),
        (HAZE_ASKED, &HAZE_ASKED_CODE),
        (HAZE_PASS, &HAZE_PASS_CODE),
    ];
    if let Some(offset) = differs(base, &sites) {
        tracing::warn!(target: "host", at = format_args!("{offset:#x}"), "the game's choice of its heat haze differs from the known build's; the haze's pass runs and only its shaders leave it out (RAVANA_HEAT_HAZE)");
        return;
    }
    HAZE_LEFT_OUT.store(true, Ordering::Relaxed);
    let hook = haze as *const () as usize;
    match unsafe { detour::detour(base + HAZE, &HAZE_START, &[], hook, &HAZE_AT) } {
        Ok(()) => {
            tracing::info!(target: "host", "the game skips its heat haze: the pass does not run (RAVANA_HEAT_HAZE=0)");
        }
        Err(error) => {
            tracing::warn!(target: "host", %error, "the game's heat haze predicate could not be taken over; the haze's pass runs and only its shaders leave it out (RAVANA_HEAT_HAZE)");
        }
    }
}

/// Has the game skip the depth of field in the image at `base`: the
/// mode's store left out.
fn skip_depth_of_field(base: usize) {
    let sites: [(usize, &[u8]); 4] = [
        (MODE, &MODE_CODE),
        (MADE, &MADE_CODE),
        (MODE_PASS, &MODE_PASS_CODE),
        (MODE_TEST, &MODE_TEST_CODE),
    ];
    if let Some(offset) = differs(base, &sites) {
        tracing::warn!(target: "host", at = format_args!("{offset:#x}"), "the game's depth of field differs from the known build's; its passes run and only their shaders leave it out (RAVANA_DEPTH_OF_FIELD)");
        return;
    }
    let store = &MODE_CODE[MODE_STORE..MODE_STORE + STORE];
    match unsafe { detour::rewrite(base + MODE + MODE_STORE, store, &NO_STORE) } {
        Ok(()) => {
            tracing::info!(target: "host", "the game skips its depth of field: its mode stays off and its passes do not run (RAVANA_DEPTH_OF_FIELD=0)");
        }
        Err(error) => {
            tracing::warn!(target: "host", %error, "the depth of field's mode store could not be rewritten; its passes run and only their shaders leave it out (RAVANA_DEPTH_OF_FIELD)");
        }
    }
}

/// Has the game skip the depth of field and the heat haze the switches
/// leave out, in the image at `base`, whose executable hashes to `build`.
/// Called before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    let focus = left_out(DEPTH_OF_FIELD.get());
    let haze = left_out(HEAT_HAZE.get());
    if !focus && !haze {
        return;
    }
    if build.and_then(ravana_title::hooks::hooks).is_none() {
        tracing::info!(target: "host", "this build is unknown to Ravana; the depth of field and heat haze left out run their passes, and only their shaders leave them out");
        return;
    }
    if focus {
        skip_depth_of_field(base);
    }
    if haze {
        skip_haze(base);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        HAZE, HAZE_ASKED, HAZE_ASKED_CODE, HAZE_FLAG, HAZE_FLAG_CODE, HAZE_PASS, HAZE_PASS_CODE,
        HAZE_START, MADE, MADE_CODE, MODE, MODE_CODE, MODE_PASS, MODE_PASS_CODE, MODE_STORE,
        MODE_TEST, MODE_TEST_CODE, NO_STORE, STORE, left_out,
    };

    /// The target of the call at `from` in the code at `at`.
    fn called(code: &[u8], at: usize, from: usize) -> usize {
        let displacement = i32::from_le_bytes(code[from + 1..from + 5].try_into().unwrap());
        (at + from + 5).wrapping_add_signed(isize::try_from(displacement).unwrap())
    }

    /// A switch leaves its effect out at `0` alone, spaces around it
    /// ignored, as the translator reads it.
    #[test]
    fn only_zero_leaves_an_effect_out() {
        assert!(left_out(Some("0")));
        assert!(left_out(Some(" 0 ")));
        assert!(!left_out(Some("1")));
        assert!(!left_out(Some("")));
        assert!(!left_out(None));
    }

    /// Both callers ask the predicate; the mode's store, the state's making
    /// and the pass's test name the same field, the test its mode test;
    /// the store's stand-in is as long and writes nothing.
    #[test]
    fn the_sites_name_the_predicate_and_the_mode() {
        assert_eq!(called(&HAZE_FLAG_CODE, HAZE_FLAG, 0), HAZE);
        assert_eq!(called(&HAZE_ASKED_CODE, HAZE_ASKED, 0), HAZE);
        let field = &MODE_CODE[MODE_STORE + 2..MODE_STORE + STORE];
        assert_eq!(&MADE_CODE[11..15], field);
        assert_eq!(&MODE_PASS_CODE[2..6], field);
        assert_eq!(called(&MODE_PASS_CODE, MODE_PASS, 6), MODE_TEST);
        assert_eq!(MODE_CODE[MODE_STORE..MODE_STORE + 2], [0x89, 0x86]);
        assert_eq!(NO_STORE.len(), STORE);
        assert_eq!(NO_STORE[..3], [0x66, 0x0F, 0x1F]);
    }

    /// Where `RAVANA_GAME_DIR` names the game's folder, its executable
    /// holds every site.
    #[test]
    fn the_games_executable_holds_the_effects_sites() {
        let Some(game) = crate::tests::game_executable() else {
            return;
        };
        for (offset, code) in [
            (HAZE, HAZE_START.as_slice()),
            (HAZE_FLAG, HAZE_FLAG_CODE.as_slice()),
            (HAZE_ASKED, HAZE_ASKED_CODE.as_slice()),
            (HAZE_PASS, HAZE_PASS_CODE.as_slice()),
            (MODE, MODE_CODE.as_slice()),
            (MADE, MADE_CODE.as_slice()),
            (MODE_PASS, MODE_PASS_CODE.as_slice()),
            (MODE_TEST, MODE_TEST_CODE.as_slice()),
        ] {
            assert_eq!(
                crate::tests::image_bytes(&game, u32::try_from(offset).unwrap(), code.len()),
                Some(code.to_vec()),
                "{offset:#x}"
            );
        }
    }
}
