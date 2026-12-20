//! The scene's exposure keeps easing when the phone comes up or goes away,
//! unless `RAVANA_PHONE_EXPOSURE=0`. The phone's script sets a modifier of
//! the game's light by its hash, `0x89FC4A95`, which blurs the scene behind
//! the phone, and clears it when the phone goes. The game's set of a
//! script's modifier (`+0x3C23680`) and its clear (`+0x3C35F40`) each end
//! in its request (`+0x5B7D8F0`), which writes 3 into a counter
//! (`+0x7659800`); while the counter is above 0 the auto exposure
//! (`+0x55530A0`) drops its averaged history and counts it down, one a
//! frame, and so takes its target at once rather than easing to it: the
//! scene stepped brighter or darker on the frame the phone came up, and
//! back on the frame it went. Ravana's functions take the place of the
//! set and the clear, and around the phone's set, and a clear while the
//! phone's modifier is the one set, put back in the counter what it held
//! before, where it then holds the call's own request; a frame that
//! counted it down in between keeps its count. The modifier and its blur
//! stay, and every other set, clear and camera cut asks as before. Build
//! 1.0.2.1 only: the set and the clear whole, the request and the
//! exposure's read and count down of the counter are checked first.

use std::sync::atomic::{AtomicI32, AtomicU32, AtomicUsize, Ordering};

use ravana_core::switches::{Flag, Rule};
use ravana_sys::patch::{self, detour};

/// Whether the phone leaves the scene's exposure easing:
/// `RAVANA_PHONE_EXPOSURE`, on unless 0.
static PHONE_EXPOSURE: Flag = Flag::new("RAVANA_PHONE_EXPOSURE", Rule::OnUnlessZero);

/// The set of a script's modifier by its hash, the hash in `ecx`.
const SET: usize = 0x3C2_3680;

/// The set whole: its frame, the lookup of the hash's index, the index
/// stored as the script's modifier, no modifier to blend to, and the
/// request of 3.
const SET_CODE: [u8; 48] = [
    0x48, 0x83, 0xEC, 0x28, 0x89, 0xCA, 0x48, 0x8D, 0x0D, 0x33, 0x32, 0xF2, 0x06, 0xE8, 0xAE, 0xE9,
    0xA5, 0xFC, 0x89, 0x05, 0x6C, 0x84, 0xF2, 0x06, 0xC7, 0x05, 0x6A, 0x84, 0xF2, 0x06, 0xFF, 0xFF,
    0xFF, 0xFF, 0xB9, 0x03, 0x00, 0x00, 0x00, 0x48, 0x83, 0xC4, 0x28, 0xE9, 0x40, 0xA2, 0xF5, 0x01,
];

/// The bytes of the set a jump covers: `sub rsp, 0x28`, `mov edx, ecx`.
const SET_COVERED: usize = 6;

/// The clear of the script's modifier.
const CLEAR: usize = 0x3C3_5F40;

/// The clear whole: no modifier at full strength, none to blend to, its
/// flag down, and the request of 3.
const CLEAR_CODE: [u8; 44] = [
    0x48, 0xB8, 0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x00, 0x80, 0x3F, 0xB9, 0x03, 0x00, 0x00, 0x00, 0x48,
    0x89, 0x05, 0xAE, 0x5B, 0xF1, 0x06, 0xC7, 0x05, 0xAC, 0x5B, 0xF1, 0x06, 0xFF, 0xFF, 0xFF, 0xFF,
    0xC6, 0x05, 0xB1, 0x5B, 0xF1, 0x06, 0x00, 0xE9, 0x84, 0x79, 0xF4, 0x01,
];

/// The bytes of the clear a jump covers: `movabs rax`.
const CLEAR_COVERED: usize = 10;

/// The request: `mov [rip+...], ecx`, the counter, and `ret`.
const REQUEST: usize = 0x5B7_D8F0;

/// The bytes at [`REQUEST`].
const REQUEST_CODE: [u8; 7] = [0x89, 0x0D, 0x0A, 0xBF, 0xAD, 0x01, 0xC3];

/// The exposure's read of the counter: `mov r8d, [rip+...]`.
const READ: usize = 0x555_30D8;

/// The bytes at [`READ`].
const READ_CODE: [u8; 7] = [0x44, 0x8B, 0x05, 0x21, 0x67, 0x10, 0x02];

/// The exposure's count down: `dec r8d`, `mov [rip+...], r8d`.
const COUNT_DOWN: usize = 0x555_322F;

/// The bytes at [`COUNT_DOWN`].
const COUNT_DOWN_CODE: [u8; 10] = [0x41, 0xFF, 0xC8, 0x44, 0x89, 0x05, 0xC7, 0x65, 0x10, 0x02];

/// The counter.
const COUNTER: usize = 0x765_9800;

/// The script's modifier, its index among the game's, -1 for none.
const SCRIPT_MODIFIER: usize = 0xAB4_BB04;

/// What the set and the clear write in the counter.
const ASKED: u32 = 3;

/// The hash of the phone's modifier.
const PHONE: u32 = 0x89FC_4A95;

/// The set as it was.
static SET_AT: AtomicUsize = AtomicUsize::new(0);

/// The clear as it was.
static CLEAR_AT: AtomicUsize = AtomicUsize::new(0);

/// The image's base, once the set and the clear are taken over.
static BASE: AtomicUsize = AtomicUsize::new(0);

/// The phone modifier's index, once its set has run; -1 before.
static PHONE_INDEX: AtomicI32 = AtomicI32::new(-1);

/// The set or the clear: the hash, which the clear does not read; the
/// index the set looked up, which no caller reads.
type Call = extern "system" fn(u32) -> u64;

/// Runs `call` and, where `phone`, puts back in `counter` what it held
/// before, if it then holds the call's own request.
fn kept(counter: &AtomicU32, phone: bool, call: impl FnOnce() -> u64) -> u64 {
    let before = counter.load(Ordering::Relaxed);
    let answer = call();
    if phone {
        let _ = counter.compare_exchange(ASKED, before, Ordering::Relaxed, Ordering::Relaxed);
    }
    answer
}

/// Whether the script's modifier `current` is the phone's, whose index is
/// `phone` once known, -1 before.
const fn is_phone(current: i32, phone: i32) -> bool {
    current >= 0 && current == phone
}

/// The counter of the image at `base`.
///
/// # Safety
///
/// `base` is the image's, whose counter lies in its data for the process's
/// life.
unsafe fn counter(base: usize) -> &'static AtomicU32 {
    let at = std::ptr::with_exposed_provenance_mut::<u32>(base + COUNTER);
    unsafe { AtomicU32::from_ptr(at) }
}

/// The counter of frames the auto exposure takes its target at once, as
/// the game holds it now; none before [`install`] checked the build's
/// sites or with `RAVANA_PHONE_EXPOSURE=0`.
pub(crate) fn exposure_count() -> Option<u32> {
    let base = BASE.load(Ordering::Acquire);
    (base != 0).then(|| unsafe { counter(base) }.load(Ordering::Relaxed))
}

/// The script's modifier of the image at `base`.
///
/// # Safety
///
/// As for [`counter`].
unsafe fn script_modifier(base: usize) -> i32 {
    let at = std::ptr::with_exposed_provenance::<i32>(base + SCRIPT_MODIFIER);
    unsafe { at.read_volatile() }
}

/// The game's function whose address `slot` holds.
fn game(slot: &AtomicUsize) -> Call {
    unsafe { std::mem::transmute::<usize, Call>(slot.load(Ordering::Acquire)) }
}

/// In place of the set: the set as it was, the counter kept for the
/// phone's modifier, whose index is noted.
extern "system" fn set(hash: u32) -> u64 {
    let base = BASE.load(Ordering::Acquire);
    let phone = hash == PHONE;
    let answer = kept(unsafe { counter(base) }, phone, || game(&SET_AT)(hash));
    if phone {
        PHONE_INDEX.store(unsafe { script_modifier(base) }, Ordering::Relaxed);
    }
    answer
}

/// In place of the clear: the clear as it was, the counter kept while the
/// phone's modifier is the one set.
extern "system" fn clear(unused: u32) -> u64 {
    let base = BASE.load(Ordering::Acquire);
    let current = unsafe { script_modifier(base) };
    let phone = is_phone(current, PHONE_INDEX.load(Ordering::Relaxed));
    kept(unsafe { counter(base) }, phone, || game(&CLEAR_AT)(unused))
}

/// Takes over the set and the clear of a script's modifier in the image at
/// `base`, whose executable hashes to `build`, unless
/// `RAVANA_PHONE_EXPOSURE=0`: every site checked first, the game's code
/// kept where one differs, said once. Called before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if !PHONE_EXPOSURE.on() {
        return;
    }
    if build.and_then(ravana_title::hooks::hooks).is_none() {
        tracing::info!(target: "host", "this build is unknown to Ravana; the phone steps the scene's exposure as the game has it (RAVANA_PHONE_EXPOSURE)");
        return;
    }
    let sites: [(usize, &[u8]); 5] = [
        (SET, &SET_CODE),
        (CLEAR, &CLEAR_CODE),
        (REQUEST, &REQUEST_CODE),
        (READ, &READ_CODE),
        (COUNT_DOWN, &COUNT_DOWN_CODE),
    ];
    if let Some((offset, _)) = sites
        .iter()
        .find(|(offset, code)| !patch::holds(base + offset, code))
    {
        tracing::warn!(target: "host", at = format_args!("{offset:#x}"), "the game's script modifiers differ from the known build's; the phone steps the scene's exposure as the game has it (RAVANA_PHONE_EXPOSURE)");
        return;
    }
    BASE.store(base, Ordering::Release);
    let hooks: [(usize, &[u8], usize, &AtomicUsize); 2] = [
        (
            SET,
            &SET_CODE[..SET_COVERED],
            set as *const () as usize,
            &SET_AT,
        ),
        (
            CLEAR,
            &CLEAR_CODE[..CLEAR_COVERED],
            clear as *const () as usize,
            &CLEAR_AT,
        ),
    ];
    for (offset, covered, hook, original) in hooks {
        if let Err(error) = unsafe { detour::detour(base + offset, covered, &[], hook, original) } {
            tracing::warn!(target: "host", at = format_args!("{offset:#x}"), %error, "a script modifier's function could not be taken over; the phone may step the scene's exposure (RAVANA_PHONE_EXPOSURE)");
            return;
        }
    }
    tracing::info!(target: "host", "the phone's modifier leaves the scene's exposure easing (RAVANA_PHONE_EXPOSURE)");
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::{
        ASKED, CLEAR, CLEAR_CODE, CLEAR_COVERED, COUNT_DOWN, COUNT_DOWN_CODE, COUNTER, READ,
        READ_CODE, REQUEST, REQUEST_CODE, SCRIPT_MODIFIER, SET, SET_CODE, SET_COVERED, is_phone,
        kept,
    };

    /// Where in [`SET_CODE`] the script's modifier is stored, its 32-bit
    /// displacement and the instruction's end.
    const SET_STORE: (usize, usize) = (20, 24);

    /// The address a 32-bit displacement at `field` names in the code at
    /// `at`, its instruction ending at `end`.
    fn named(code: &[u8], at: usize, field: usize, end: usize) -> usize {
        let displacement = i32::from_le_bytes(code[field..field + 4].try_into().unwrap());
        (at + end).wrapping_add_signed(isize::try_from(displacement).unwrap())
    }

    /// The phone's call gives the counter back what it held, unless a
    /// frame counted the request down in between; another modifier's call
    /// leaves its request.
    #[test]
    fn the_phones_request_gives_the_counter_back() {
        let cases = [
            ("nothing pending", true, 0, ASKED, 0),
            ("a cut's reset pending", true, 2, ASKED, 2),
            ("another modifier", false, 0, ASKED, ASKED),
            ("a frame counted it down", true, 0, 2, 2),
        ];
        for (name, phone, before, after, want) in cases {
            let counter = AtomicU32::new(before);
            let answer = kept(&counter, phone, || {
                counter.store(after, Ordering::Relaxed);
                7
            });
            assert_eq!(answer, 7, "{name}");
            assert_eq!(counter.load(Ordering::Relaxed), want, "{name}");
        }
    }

    /// Only the phone's modifier, once its set has run, is the phone's.
    #[test]
    fn only_the_phones_modifier_is_the_phones() {
        assert!(is_phone(3553, 3553));
        assert!(!is_phone(63, 3553));
        assert!(!is_phone(-1, -1));
    }

    /// The set and the clear store the script's modifier and end in the
    /// request, which writes the counter the exposure reads and counts
    /// down; the covered bytes are the functions' first whole
    /// instructions, before any relative operand.
    #[test]
    fn the_sites_name_the_counter_and_the_modifier() {
        let (field, end) = SET_STORE;
        assert_eq!(named(&SET_CODE, SET, field, end), SCRIPT_MODIFIER);
        assert_eq!(named(&CLEAR_CODE, CLEAR, 18, 22), SCRIPT_MODIFIER);
        assert_eq!(named(&SET_CODE, SET, 44, 48), REQUEST);
        assert_eq!(named(&CLEAR_CODE, CLEAR, 40, 44), REQUEST);
        assert_eq!(&SET_CODE[34..39], &[0xB9, 0x03, 0x00, 0x00, 0x00]);
        assert_eq!(&CLEAR_CODE[10..15], &[0xB9, 0x03, 0x00, 0x00, 0x00]);
        assert_eq!(named(&REQUEST_CODE, REQUEST, 2, 6), COUNTER);
        assert_eq!(named(&READ_CODE, READ, 3, 7), COUNTER);
        assert_eq!(named(&COUNT_DOWN_CODE, COUNT_DOWN, 6, 10), COUNTER);
        assert_eq!(
            &SET_CODE[..SET_COVERED],
            &[0x48, 0x83, 0xEC, 0x28, 0x89, 0xCA]
        );
        assert_eq!(CLEAR_CODE[..2], [0x48, 0xB8]);
        assert_eq!(CLEAR_COVERED, 10);
    }

    /// Where `RAVANA_GAME_DIR` names the game's folder, its executable
    /// holds every site.
    #[test]
    fn the_games_executable_holds_the_modifiers_sites() {
        let Some(game) = crate::tests::game_executable() else {
            return;
        };
        for (offset, code) in [
            (SET, SET_CODE.as_slice()),
            (CLEAR, CLEAR_CODE.as_slice()),
            (REQUEST, REQUEST_CODE.as_slice()),
            (READ, READ_CODE.as_slice()),
            (COUNT_DOWN, COUNT_DOWN_CODE.as_slice()),
        ] {
            assert_eq!(
                crate::tests::image_bytes(&game, u32::try_from(offset).unwrap(), code.len()),
                Some(code.to_vec()),
                "{offset:#x}"
            );
        }
    }
}
