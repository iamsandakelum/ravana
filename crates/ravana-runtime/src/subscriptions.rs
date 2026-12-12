//! The game's late unsubscribes, checked (`RAVANA_SUBSCRIPTION_CHECK`, on
//! unless `0`). An entry of one of the game's registries of subscribers
//! names its registry, and the unsubscribe reads that name without the
//! lock, then takes the list's lock word and walks the list and the
//! registry's arrays of records. The registry's destructor takes every
//! entry out of each list under its lock, clearing each entry's name, then
//! frees the arrays without the locks. An unsubscribe that read the name
//! before and took the lock after walked arrays being freed: the game
//! stopped at `+0x5402613`, reading a record through the pointer the
//! destructor had just cleared. The race is in the game's own code, on any
//! machine.
//!
//! Each list's unsubscribe now starts with a jump to a check of Ravana's,
//! placed near it with unwind data of its own. An entry names a registry
//! from before it is listed until it is out of the list, so the check first
//! compares the name the entry holds with the registry, and an entry whose
//! name is already cleared returns without touching the registry at all,
//! which may by then be freed. Otherwise the check takes the lock word as
//! the game does and compares again: under the lock the two agree exactly
//! while the entry is listed, and the destructor frees the arrays only
//! after its own turn under that lock, so they stay whole while the check
//! holds it. When they agree the game's walk goes on with the lock taken
//! and the stack as the game's push of `rax` left it; when the destructor
//! has cleared the name meanwhile, the check gives the lock back, where it
//! took it, and returns. While it waits on the lock it compares at each
//! turn, so an entry the destructor's turn takes out returns at once,
//! without touching the lock word again: the registry holding it may be
//! freed as soon as the destructor gives the lock back. Each way out is
//! counted, and a line each second tells the count when it moves. `0`
//! leaves the game's code as it is.

use std::sync::atomic::{AtomicU64, Ordering};

use ravana_core::switches::{Flag, Rule};
use ravana_sys::patch::{self, Frame, PatchError, detour};
use ravana_title::hooks::Unsubscribe;

/// `RAVANA_SUBSCRIPTION_CHECK`: on unless `0`, which leaves the game's
/// unsubscribes as they are.
static SUBSCRIPTION_CHECK: Flag = Flag::new("RAVANA_SUBSCRIPTION_CHECK", Rule::OnUnlessZero);

/// The late unsubscribes that found their registry's destructor had taken
/// their entry out, before the lock or under it, since the start.
static GONE: AtomicU64 = AtomicU64::new(0);

/// The count the line last told.
static TOLD: AtomicU64 = AtomicU64::new(0);

/// The check's frame: its push of `rax`, one byte, as the game's own.
const FRAME: Frame = Frame {
    prolog: 1,
    bytes: 8,
};

/// The bytes of a check's code.
const CHECK_BYTES: u64 = 0x58;

/// The code of the check in front of an unsubscribe whose list's lock word
/// lies `lock_at` bytes into a registry, an entry naming its registry
/// `registry_at` bytes in; it goes on at `join` and counts at `count`. It
/// is entered with the registry in `rcx` and the entry in `rdx`:
///
/// ```text
///        push rax                      ; the slot the game's walk pops
///        cmp [rdx+registry], rcx
///        jne early
///        mov r8d, 1
/// take:  xor eax, eax
///        lock cmpxchg [rcx+lock], r8d
///        cmp eax, 1                    ; only a word of 1 is waited on,
///        jne held                      ; as the game waits
/// wait:  pause
///        cmp [rdx+registry], rcx       ; taken out while waiting: the
///        jne early                     ; lock word is left alone
///        cmp dword [rcx+lock], 1
///        je wait
///        jmp take
/// held:  cmp [rdx+registry], rcx
///        jne gone
///        mov r8, join
///        jmp r8
/// gone:  test eax, eax                 ; given back only where taken
///        jne early
///        mov dword [rcx+lock], 0
/// early: mov r8, count
///        lock inc qword [r8]
///        pop rax
///        ret
/// ```
///
/// The way to the join is through a register: Windows reads a direct jump
/// out of a function as a tail call, and would unwind a thread standing on
/// it as if the pushed slot were the return address. None when an offset
/// is past a byte's displacement.
pub(crate) fn check_code(
    lock_at: usize,
    registry_at: usize,
    join: u64,
    count: u64,
) -> Option<Vec<u8>> {
    let lock = u8::try_from(lock_at).ok().filter(|&at| at < 0x80)?;
    let registry = u8::try_from(registry_at).ok().filter(|&at| at < 0x80)?;
    let mut code = vec![0x50, 0x48, 0x39, 0x4A, registry, 0x75, 0x41];
    code.extend([0x41, 0xB8, 0x01, 0x00, 0x00, 0x00]);
    code.extend([0x31, 0xC0, 0xF0, 0x44, 0x0F, 0xB1, 0x41, lock]);
    code.extend([0x83, 0xF8, 0x01, 0x75, 0x10]);
    code.extend([0xF3, 0x90, 0x48, 0x39, 0x4A, registry, 0x75, 0x26]);
    code.extend([0x83, 0x79, lock, 0x01, 0x74, 0xF2, 0xEB, 0xE3]);
    code.extend([0x48, 0x39, 0x4A, registry, 0x75, 0x0D, 0x49, 0xB8]);
    code.extend(join.to_le_bytes());
    code.extend([0x41, 0xFF, 0xE0]);
    code.extend([0x85, 0xC0, 0x75, 0x07]);
    code.extend([0xC7, 0x41, lock, 0x00, 0x00, 0x00, 0x00, 0x49, 0xB8]);
    code.extend(count.to_le_bytes());
    code.extend([0xF0, 0x49, 0xFF, 0x00, 0x58, 0xC3]);
    Some(code)
}

/// Places the check for `unsubscribe` near `site`, the unsubscribe's
/// start, going on at `join` and counting at `count`, an entry naming its
/// registry `registry_at` bytes in; the check's address.
///
/// # Errors
///
/// Returns why no check was placed.
pub(crate) fn place_check(
    site: u64,
    unsubscribe: Unsubscribe,
    registry_at: usize,
    join: u64,
    count: u64,
) -> Result<u64, PatchError> {
    patch::place_function(site, CHECK_BYTES, FRAME, |_| {
        check_code(unsubscribe.lock_at, registry_at, join, count)
    })
}

/// Puts the check in front of `unsubscribe` in the image at `base`, an
/// entry naming its registry `registry_at` bytes in, once its start up to
/// its join is the one expected.
///
/// # Errors
///
/// Returns why the unsubscribe is left as it is.
fn put_in_front(
    base: usize,
    unsubscribe: Unsubscribe,
    registry_at: usize,
) -> Result<(), PatchError> {
    let target = base + unsubscribe.offset;
    if !patch::holds(target, unsubscribe.start) {
        return Err(PatchError::Mismatch);
    }
    let covered = unsubscribe
        .start
        .get(..unsubscribe.covered)
        .ok_or(PatchError::Unplaced)?;
    let site = u64::try_from(target).map_err(|_| PatchError::OutOfReach)?;
    let join = u64::try_from(base + unsubscribe.join()).map_err(|_| PatchError::OutOfReach)?;
    let count =
        u64::try_from(std::ptr::from_ref(&GONE).addr()).map_err(|_| PatchError::OutOfReach)?;
    let placed = place_check(site, unsubscribe, registry_at, join, count)?;
    let hook = usize::try_from(placed).map_err(|_| PatchError::OutOfReach)?;
    unsafe { detour::replace(target, covered, hook) }
}

/// Puts the check in front of both unsubscribes of the image at `base`,
/// whose executable hashes to `build`, unless `RAVANA_SUBSCRIPTION_CHECK`
/// is `0` or Ravana does not know the build: an unsubscribe whose start
/// differs is left as it is, said in a line. Called before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if !SUBSCRIPTION_CHECK.on() {
        tracing::info!(target: "runtime", "the game's unsubscribes are left as they are (RAVANA_SUBSCRIPTION_CHECK=0)");
        return;
    }
    let Some(hooks) = build.and_then(ravana_title::hooks::hooks) else {
        tracing::info!(target: "runtime", "this build is unknown to Ravana; the game's unsubscribes are left as they are");
        return;
    };
    let table = hooks.unsubscribes;
    let mut placed = 0_usize;
    for (name, unsubscribe) in table.functions() {
        match put_in_front(base, unsubscribe, table.registry_at) {
            Ok(()) => placed += 1,
            Err(error) => {
                tracing::warn!(target: "runtime", function = name, offset = format_args!("{:#x}", unsubscribe.offset), %error, "an unsubscribe is left as it is: a late one may still walk the arrays of a registry being destroyed");
            }
        }
    }
    if placed > 0 {
        ravana_graphics::output::meter::add_speaker(speak);
        tracing::info!(target: "runtime", placed, "late unsubscribes leave a registry its destructor has emptied alone (RAVANA_SUBSCRIPTION_CHECK)");
    }
}

/// Tells, once a second when it moved, how many late unsubscribes found
/// their registry already gone since the start.
fn speak(_frames: u64, _long: bool) {
    let gone = GONE.load(Ordering::Relaxed);
    if TOLD.swap(gone, Ordering::Relaxed) == gone {
        return;
    }
    tracing::info!(target: "runtime", gone, "late unsubscribes found their registry already gone");
}

#[cfg(test)]
mod tests;
