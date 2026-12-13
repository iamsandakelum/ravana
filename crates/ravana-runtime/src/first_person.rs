//! The game's first-person view, unless `RAVANA_FIRST_PERSON=0`. The
//! game's own test picks the first-person camera when its view mode is 2,
//! and none of its controls sets that mode. While first person is asked
//! for, Ravana's code at the entry of the game's camera selector, on the
//! game's camera thread, holds the mode at 2; once it no longer is, the
//! mode the game had is put back. F7 and `[controls] first_person` ask
//! for it. Until first person is first asked for, the code returns at
//! once and never calls the game's view accessor, so loads and starts run
//! the game's camera code as it is. Build 1.0.2.1 only: the selector's
//! first instructions and the view's accessor are checked before anything
//! is written.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use ravana_sys::patch::{self, detour};

/// The game's camera selector, from the image's base.
const SELECT: usize = 0x083_17A0;

/// Its first instructions, five pushes, which the detour moves.
const SELECT_START: [u8; 7] = [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53];

/// The function that gives the object holding the view mode, from the
/// image's base.
const VIEW: usize = 0x507_3C20;

/// Its first instructions.
const VIEW_START: [u8; 5] = [0x48, 0x83, 0xEC, 0x28, 0xE8];

/// Where the view mode sits in that object.
const MODE_AT: usize = 0x98;

/// The view mode of first person.
const FIRST_PERSON: u32 = 2;

/// The selector as it was, once detoured.
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// The view's accessor, once the selector is detoured.
static ACCESSOR: AtomicUsize = AtomicUsize::new(0);

/// Whether the mode is held at first person.
static HELD: AtomicBool = AtomicBool::new(false);

/// The mode the game had before it was held.
static SAVED: AtomicU32 = AtomicU32::new(0);

/// The view's accessor: no arguments, the object's address back.
type Accessor = extern "system" fn() -> usize;

/// What the view mode becomes, the mode being `mode`, first person asked
/// for or not, `asked`, the mode held or not, `held`, and the game's own
/// before it was held, `saved`: first person while it is asked for, the
/// game's own put back once it is not; `None` to leave it.
const fn chosen(mode: u32, asked: bool, held: bool, saved: u32) -> Option<u32> {
    if asked {
        if mode == FIRST_PERSON {
            None
        } else {
            Some(FIRST_PERSON)
        }
    } else if held {
        Some(saved)
    } else {
        None
    }
}

/// At the entry of the game's camera selector, on the game's camera
/// thread: the view mode held at first person while it is asked for, and
/// the game's own put back once it no longer is.
extern "system" fn selecting() {
    let asked = ravana_input::view::first_person();
    let held = HELD.load(Ordering::Relaxed);
    if !asked && !held {
        return;
    }
    let accessor = ACCESSOR.load(Ordering::Acquire);
    if accessor == 0 {
        return;
    }
    let view = unsafe { std::mem::transmute::<usize, Accessor>(accessor) }();
    if view < 0x1_0000 {
        return;
    }
    let mode = (view + MODE_AT) as *mut u32;
    let now = unsafe { mode.read_unaligned() };
    let Some(next) = chosen(now, asked, held, SAVED.load(Ordering::Relaxed)) else {
        return;
    };
    if asked && !held {
        SAVED.store(now, Ordering::Relaxed);
    }
    HELD.store(asked, Ordering::Relaxed);
    unsafe { mode.write_unaligned(next) };
}

/// In place of the game's camera selector, whose arguments are not known:
/// the flags, the integer registers an argument may come in and the first
/// six vector registers are kept over [`selecting`], which is called with
/// its shadow space and the stack on 16 bytes, and the selector as it was
/// then runs with all of them as they came.
#[unsafe(naked)]
extern "system" fn select() {
    core::arch::naked_asm!(
        "push rcx",
        "push rdx",
        "push r8",
        "push r9",
        "push r10",
        "push r11",
        "push rax",
        "pushfq",
        "sub rsp, 0x88",
        "movdqu [rsp + 0x28], xmm0",
        "movdqu [rsp + 0x38], xmm1",
        "movdqu [rsp + 0x48], xmm2",
        "movdqu [rsp + 0x58], xmm3",
        "movdqu [rsp + 0x68], xmm4",
        "movdqu [rsp + 0x78], xmm5",
        "call {selecting}",
        "movdqu xmm5, [rsp + 0x78]",
        "movdqu xmm4, [rsp + 0x68]",
        "movdqu xmm3, [rsp + 0x58]",
        "movdqu xmm2, [rsp + 0x48]",
        "movdqu xmm1, [rsp + 0x38]",
        "movdqu xmm0, [rsp + 0x28]",
        "add rsp, 0x88",
        "popfq",
        "pop rax",
        "pop r11",
        "pop r10",
        "pop r9",
        "pop r8",
        "pop rdx",
        "pop rcx",
        "jmp qword ptr [rip + {original}]",
        selecting = sym selecting,
        original = sym ORIGINAL,
    )
}

/// Whether `value`, the `RAVANA_FIRST_PERSON` switch, asks for the
/// detour: unless `0`. The detour asks the game's view accessor only once
/// first person is asked for, so the game's camera code runs as it is
/// until F7 or `[controls] first_person` asks.
fn asked_by(value: Option<&std::ffi::OsStr>) -> bool {
    value.is_none_or(|value| value != "0")
}

/// Detours the game's camera selector in the image at `base` whose
/// executable hashes to `build`, unless `RAVANA_FIRST_PERSON=0`, with the
/// build and its code the ones known. Called before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if !asked_by(std::env::var_os("RAVANA_FIRST_PERSON").as_deref()) {
        return;
    }
    if build.and_then(ravana_title::hooks::hooks).is_none() {
        return;
    }
    if !patch::holds(base + VIEW, &VIEW_START) {
        tracing::warn!(target: "host", "the game's view differs from the known build; F7 does nothing (RAVANA_FIRST_PERSON)");
        return;
    }
    ACCESSOR.store(base + VIEW, Ordering::Release);
    let hook = select as *const () as usize;
    match unsafe { detour::detour(base + SELECT, &SELECT_START, &[], hook, &ORIGINAL) } {
        Ok(()) => {
            tracing::info!(target: "host", "F7 and [controls] first_person switch the game's first-person view (RAVANA_FIRST_PERSON)");
        }
        Err(error) => {
            ACCESSOR.store(0, Ordering::Release);
            tracing::warn!(target: "host", %error, "the game's camera selector could not be taken; F7 does nothing (RAVANA_FIRST_PERSON)");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{FIRST_PERSON, chosen};

    /// First person asked for sets the mode unless it is set already; no
    /// longer asked for, the game's own comes back once, and otherwise the
    /// mode is left.
    #[test]
    fn holds_and_gives_back() {
        assert_eq!(chosen(0, true, false, 0), Some(FIRST_PERSON));
        assert_eq!(chosen(FIRST_PERSON, true, true, 1), None);
        assert_eq!(chosen(1, true, true, 0), Some(FIRST_PERSON));
        assert_eq!(chosen(FIRST_PERSON, false, true, 1), Some(1));
        assert_eq!(chosen(1, false, false, 0), None);
    }

    /// The detour is on unless the switch is `0`: unset and `1` place it,
    /// `0` leaves the game's camera selector alone.
    #[test]
    fn on_unless_switched_off() {
        use std::ffi::OsStr;
        assert!(super::asked_by(None));
        assert!(!super::asked_by(Some(OsStr::new("0"))));
        assert!(super::asked_by(Some(OsStr::new("1"))));
    }
}
