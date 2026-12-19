//! The game's vehicle pool held whole across a vehicle's update, unless
//! `RAVANA_VEHICLE_POOL_LOCK=0`. The pool's nodes are guarded by a
//! recursive lock of the game's (`+0x76B8E70`), which the per-object update
//! (`+0xBC0380`) takes and lets go of again in each of its steps, so a job
//! on another thread can change the nodes between two steps, and the next
//! step works on nodes no longer as the last one left them: the pool is
//! corrupted. Ravana's function takes the place of the update's one call
//! (`+0x82CD41`) and holds the lock across the whole update, the update's
//! own takes nesting in it. The update takes no other lock between its
//! steps, and its steps take what else they take while they hold the nodes
//! lock already, so no new order of locks arises. Build 1.0.2.1 only: the
//! call, the update's start, the lock's take and let-go and a step's take
//! of that lock are checked before anything is written.

use std::sync::atomic::{AtomicUsize, Ordering};

use ravana_core::switches::{Flag, Rule};
use ravana_sys::patch;

/// Whether the vehicle pool's nodes lock is held across a vehicle's
/// update: `RAVANA_VEHICLE_POOL_LOCK`, on unless 0.
static VEHICLE_POOL_LOCK: Flag = Flag::new("RAVANA_VEHICLE_POOL_LOCK", Rule::OnUnlessZero);

/// The code around the update's one call: `sub rsp, 0x20`, `mov rcx, rbx`,
/// `mov r8, rsi`, the call at [`CALL_FROM`] into it and `add rsp, 0x20`.
/// The update takes the object in `rcx`, its size in `edx` and its part in
/// `r8`; its caller passes nothing on the stack and tests `rax`.
const AROUND_CALL: usize = 0x82_CD37;

/// The bytes at [`AROUND_CALL`].
const AROUND_CALL_CODE: [u8; 19] = [
    0x48, 0x83, 0xEC, 0x20, 0x48, 0x89, 0xD9, 0x49, 0x89, 0xF0, 0xE8, 0x3A, 0x36, 0x39, 0x00, 0x48,
    0x83, 0xC4, 0x20,
];

/// Where in [`AROUND_CALL_CODE`] the call starts.
const CALL_FROM: usize = 10;

/// The per-object update.
const UPDATE: usize = 0xBC_0380;

/// The update's first bytes: its four pushes, its frame and its read of
/// the part.
const UPDATE_START: [u8; 12] = [
    0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x28, 0x41, 0x8B, 0x68, 0x04,
];

/// The game's take of a recursive lock, the lock in `rcx`.
const TAKE: usize = 0x4B40;

/// The take's first bytes: its pushes, its frame, and its reads of the
/// lock's spin count and owner.
const TAKE_START: [u8; 18] = [
    0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x28, 0x8B, 0x69, 0x1C, 0x48,
    0x8B, 0x19,
];

/// The game's let-go of a recursive lock, the lock in `rcx`.
const LET_GO: usize = 0x4D9_DAB0;

/// The let-go's first bytes: `mov rax, [rcx]`, `dec dword [rcx+0x10]`, its
/// count of takes, and on to the release past the last.
const LET_GO_START: [u8; 18] = [
    0x48, 0x8B, 0x01, 0xFF, 0x49, 0x10, 0x75, 0x2A, 0x49, 0xB8, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xFF,
    0xFF, 0xFF,
];

/// The vehicle pool's nodes lock.
const NODES: usize = 0x76B_8E70;

/// The update's first step taking the nodes lock: `lea rcx, [rip+...]`,
/// naming [`NODES`], and the call of [`TAKE`].
const STEP_TAKES: usize = 0xBC_04D8;

/// The bytes at [`STEP_TAKES`].
const STEP_TAKES_CODE: [u8; 12] = [
    0x48, 0x8D, 0x0D, 0x91, 0x89, 0xAF, 0x06, 0xE8, 0x5C, 0x46, 0x44, 0xFF,
];

/// The nodes lock, once the call is taken over.
static LOCK_AT: AtomicUsize = AtomicUsize::new(0);

/// The lock's take.
static TAKE_AT: AtomicUsize = AtomicUsize::new(0);

/// The lock's let-go.
static LET_GO_AT: AtomicUsize = AtomicUsize::new(0);

/// The update.
static UPDATE_AT: AtomicUsize = AtomicUsize::new(0);

/// The game's take or let-go of a lock.
type Lock = extern "system" fn(usize);

/// The update: the object, its size, its part and a register more passed
/// on; its answer.
type Update = extern "system" fn(u64, u64, u64, u64) -> u64;

/// In place of the update's call: the nodes lock taken, the update run as
/// the game called it, the lock let go; the update's answer.
extern "system" fn update_held(object: u64, size: u64, part: u64, fourth: u64) -> u64 {
    let lock = LOCK_AT.load(Ordering::Acquire);
    let take = unsafe { std::mem::transmute::<usize, Lock>(TAKE_AT.load(Ordering::Acquire)) };
    let let_go = unsafe { std::mem::transmute::<usize, Lock>(LET_GO_AT.load(Ordering::Acquire)) };
    let update = unsafe { std::mem::transmute::<usize, Update>(UPDATE_AT.load(Ordering::Acquire)) };
    take(lock);
    let answer = update(object, size, part, fourth);
    let_go(lock);
    answer
}

/// Holds the vehicle pool's nodes lock across a vehicle's update in the
/// image at `base`, whose executable hashes to `build`, unless
/// `RAVANA_VEHICLE_POOL_LOCK=0`: every site checked first, the game's code
/// kept where one differs, said once. Called before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if !VEHICLE_POOL_LOCK.on() {
        return;
    }
    if build.and_then(ravana_title::hooks::hooks).is_none() {
        tracing::info!(target: "host", "this build is unknown to Ravana; the game's vehicle updates take its pool's lock as they did (RAVANA_VEHICLE_POOL_LOCK)");
        return;
    }
    let sites: [(usize, &[u8]); 5] = [
        (AROUND_CALL, &AROUND_CALL_CODE),
        (UPDATE, &UPDATE_START),
        (TAKE, &TAKE_START),
        (LET_GO, &LET_GO_START),
        (STEP_TAKES, &STEP_TAKES_CODE),
    ];
    if let Some((offset, _)) = sites
        .iter()
        .find(|(offset, code)| !patch::holds(base + offset, code))
    {
        tracing::warn!(target: "host", at = format_args!("{offset:#x}"), "the game's vehicle update differs from the known build's; it takes its pool's lock as it did (RAVANA_VEHICLE_POOL_LOCK)");
        return;
    }
    LOCK_AT.store(base + NODES, Ordering::Release);
    TAKE_AT.store(base + TAKE, Ordering::Release);
    LET_GO_AT.store(base + LET_GO, Ordering::Release);
    UPDATE_AT.store(base + UPDATE, Ordering::Release);
    let hook = update_held as *const () as usize;
    match unsafe { patch::retarget(base + AROUND_CALL + CALL_FROM, base + UPDATE, hook) } {
        Ok(()) => {
            tracing::info!(target: "host", "the game's vehicle updates run whole under the vehicle pool's nodes lock (RAVANA_VEHICLE_POOL_LOCK)");
        }
        Err(error) => {
            tracing::warn!(target: "host", %error, "the game's vehicle update's call could not be taken over; it takes its pool's lock as it did (RAVANA_VEHICLE_POOL_LOCK)");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::{
        AROUND_CALL, AROUND_CALL_CODE, CALL_FROM, LET_GO, LET_GO_AT, LET_GO_START, LOCK_AT, NODES,
        STEP_TAKES, STEP_TAKES_CODE, TAKE, TAKE_AT, TAKE_START, UPDATE, UPDATE_AT, UPDATE_START,
        update_held,
    };

    /// The stand-in lock's takes held.
    static HELD: AtomicU32 = AtomicU32::new(0);

    /// What the stand-ins saw, in order.
    static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());

    /// A stand-in take: one more take held.
    extern "system" fn take(lock: usize) {
        HELD.fetch_add(1, Ordering::Relaxed);
        SEEN.lock().unwrap().push(format!("take {lock:#x}"));
    }

    /// A stand-in let-go: one take fewer held.
    extern "system" fn let_go(lock: usize) {
        HELD.fetch_sub(1, Ordering::Relaxed);
        SEEN.lock().unwrap().push(format!("let go {lock:#x}"));
    }

    /// A stand-in update: its arguments and the takes held, and an answer
    /// made of its object.
    extern "system" fn update(object: u64, size: u64, part: u64, fourth: u64) -> u64 {
        let held = HELD.load(Ordering::Relaxed);
        SEEN.lock().unwrap().push(format!(
            "update {object:#x} {size} {part:#x} {fourth} held {held}"
        ));
        object ^ 0x55
    }

    /// The address `code`'s last four bytes name, an operand or a call's
    /// target, for `code` at `at`.
    fn named(code: &[u8], at: usize) -> usize {
        let displacement = i32::from_le_bytes(code[code.len() - 4..].try_into().unwrap());
        (at + code.len()).wrapping_add_signed(isize::try_from(displacement).unwrap())
    }

    /// The update runs between a take and a let-go of the nodes lock, with
    /// the arguments it was called with, and its answer comes back.
    #[test]
    fn the_update_runs_under_the_nodes_lock() {
        LOCK_AT.store(0x7000, Ordering::Release);
        TAKE_AT.store(take as *const () as usize, Ordering::Release);
        LET_GO_AT.store(let_go as *const () as usize, Ordering::Release);
        UPDATE_AT.store(update as *const () as usize, Ordering::Release);
        assert_eq!(update_held(0x1000, 0x8B, 0x1050, 7), 0x1000 ^ 0x55);
        assert_eq!(
            *SEEN.lock().unwrap(),
            [
                "take 0x7000",
                "update 0x1000 139 0x1050 7 held 1",
                "let go 0x7000"
            ]
        );
        assert_eq!(HELD.load(Ordering::Relaxed), 0, "let go after it");
    }

    /// The call is the update's, and the step's code takes the nodes lock
    /// through the game's take.
    #[test]
    fn the_sites_name_the_update_and_the_lock() {
        let call = &AROUND_CALL_CODE[CALL_FROM..CALL_FROM + 5];
        assert_eq!(named(call, AROUND_CALL + CALL_FROM), UPDATE);
        assert_eq!(named(&STEP_TAKES_CODE[..7], STEP_TAKES), NODES);
        assert_eq!(named(&STEP_TAKES_CODE[7..], STEP_TAKES + 7), TAKE);
    }

    /// Where `RAVANA_GAME_DIR` names the game's folder, its executable
    /// holds every site as the lock's code expects it.
    #[test]
    fn the_games_executable_holds_the_updates_sites() {
        let Some(game) = crate::tests::game_executable() else {
            return;
        };
        for (offset, code) in [
            (AROUND_CALL, AROUND_CALL_CODE.as_slice()),
            (UPDATE, UPDATE_START.as_slice()),
            (TAKE, TAKE_START.as_slice()),
            (LET_GO, LET_GO_START.as_slice()),
            (STEP_TAKES, STEP_TAKES_CODE.as_slice()),
        ] {
            assert_eq!(
                crate::tests::image_bytes(&game, u32::try_from(offset).unwrap(), code.len()),
                Some(code.to_vec()),
                "{offset:#x}"
            );
        }
    }
}
