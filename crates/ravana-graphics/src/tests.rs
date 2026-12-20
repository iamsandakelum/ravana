//! The graphics crate's tests: the spec's object, device, feature and
//! DXGI cases, each with values of its own.

mod address;
mod allocator;
mod aside;
mod bake;
mod beside;
mod binds;
mod buffer_handles;
mod calls;
mod charge;
mod clamps;
mod copies;
mod copy_slots;
mod descriptor;
mod device;
mod dxgi;
mod events;
mod features;
mod fence;
mod fill_light;
mod fills_after;
mod flight_copies;
mod fresh_tables;
mod handles;
mod heap_buffers;
mod heap_image;
pub(crate) mod host;
mod image_handles;
mod jobs;
mod landing;
mod lead_ins;
mod levels;
mod line;
mod list;
mod list_walks;
mod list_words_read;
mod memory;
mod object;
mod own;
mod pacing;
mod pages;
mod patterns_held;
mod pipeline;
mod placed;
mod queue;
mod rays;
mod readied;
mod records;
mod registry;
mod removal;
mod resource;
mod ring;
mod root_views;
mod rounds;
mod sampler;
mod samplers;
mod scratch;
mod seen;
mod standin;
mod starts;
mod steps;
mod table_lists;
mod targets;
mod tokens;
mod twin_draws;
mod twins;
mod values;
mod view_clears;
mod waits;
mod xg;

use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::{Condvar, Mutex, PoisonError};

use windows::core::GUID;

/// `QueryInterface`, `GetParent` and `GetDevice`: an id in, an object out.
type Query = unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32;

/// An enumeration: an index in, an object out.
type Enumerate = unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32;

/// A method that reads no arguments, as every unwritten one.
type Bare = unsafe extern "system" fn() -> i32;

/// The method at byte `offset` of the table of the object at `this`, as
/// the function type `F`.
///
/// # Safety
///
/// `this` is a live object, and `F` is a function pointer type a call of
/// that slot may take.
pub(crate) unsafe fn method<F: Copy>(this: *mut c_void, offset: usize) -> F {
    let table = unsafe { this.cast::<*const *const ()>().read() };
    let slot = unsafe { table.add(offset / 8) };
    let entry = unsafe { slot.read() };
    unsafe { std::mem::transmute_copy(&entry) }
}

/// Asks the object at `this` for `id` through the query at byte `offset`
/// of its table: the result and what came out, null when nothing did.
fn ask(this: *mut c_void, offset: usize, id: &GUID) -> (i32, *mut c_void) {
    let call: Query = unsafe { method(this, offset) };
    let mut out = std::ptr::dangling_mut::<c_void>();
    let result = unsafe { call(this, id, &raw mut out) };
    (result, out)
}

/// The variable that names the test a child process of the test binary is
/// made to run, [`in_own_process`].
const OWN_PROCESS: &str = "RAVANA_TEST_OWN_PROCESS";

/// Runs the test named `name`, its whole path, in a process of its own made
/// from this test binary, alone, and fails with what it printed unless it
/// passes. For tests of libraries that take the whole process, hooking
/// every graphics call or handling every fault, and of programs WARP's
/// compiler faulted on beside other tests' work, so that the tests running
/// beside them in the shared process cannot be ended by them.
pub(crate) fn in_own_process(name: &str) {
    in_own_process_with(name, &[]);
}

/// [`in_own_process`], the process given the environment variables
/// `variables` besides: for tests of switches read once a run.
pub(crate) fn in_own_process_with(name: &str, variables: &[(&str, &str)]) {
    in_own_process_told(name, variables);
}

/// [`in_own_process_with`]: what the test printed, for benches that run in
/// a process of their own.
pub(crate) fn in_own_process_told(name: &str, variables: &[(&str, &str)]) -> String {
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([name, "--exact", "--test-threads=1", "--nocapture"])
        .env(OWN_PROCESS, name)
        .envs(variables.iter().copied())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{name} in its own process: {}{}{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Whether this process is the one [`in_own_process`] made to run the test
/// named `name`.
pub(crate) fn own_process(name: &str) -> bool {
    std::env::var(OWN_PROCESS).is_ok_and(|asked| asked == name)
}

/// WARP's turn as the tests share it.
#[derive(Debug)]
struct WarpTurns {
    /// Whether a test holds the turn.
    held: bool,
    /// How many times a test gave the turn back.
    given: u64,
}

/// WARP's turn as the tests share it, [`hold_warp`].
static WARP_TURNS: Mutex<WarpTurns> = Mutex::new(WarpTurns {
    held: false,
    given: 0,
});

/// Told when a test gives WARP's turn back.
static WARP_GIVEN_BACK: Condvar = Condvar::new();

thread_local! {
    /// WARP's turn while the test on this thread holds it.
    static WARP_TURN: RefCell<Option<WarpTurn>> = const { RefCell::new(None) };
}

/// WARP's turn, held by a test's thread until the thread ends.
struct WarpTurn;

impl Drop for WarpTurn {
    /// Gives the turn back as the test's thread ends, after everything the
    /// test made is gone, and wakes the tests waiting for it.
    fn drop(&mut self) {
        let mut turns = WARP_TURNS.lock().unwrap_or_else(PoisonError::into_inner);
        turns.held = false;
        turns.given += 1;
        drop(turns);
        WARP_GIVEN_BACK.notify_all();
    }
}

/// The longest one test may keep WARP's turn while another waits for it,
/// before the waiting test fails.
const WARP_WAIT: std::time::Duration = std::time::Duration::from_secs(180);

/// Waits until no other test runs on WARP, then holds WARP's turn for the
/// rest of the test on this thread; a thread that holds it goes on. Every
/// WARP host of the process shares one device, and WARP's shader compiler
/// faults when it compiles for one test while another test works on the
/// device, destroying shaders or compiling its own, so the tests on WARP
/// run one after another.
///
/// # Panics
///
/// When the turn stays with one test for [`WARP_WAIT`] while this test
/// waits: that test likely waits for something this test holds, and a
/// failure beats a hung suite. A long line of tests that each give the
/// turn back in time does not fail.
pub(crate) fn hold_warp() {
    WARP_TURN.with(|turn| {
        let mut turn = turn.borrow_mut();
        if turn.is_some() {
            return;
        }
        let mut turns = WARP_TURNS.lock().unwrap_or_else(PoisonError::into_inner);
        let mut given = turns.given;
        let mut since = std::time::Instant::now();
        while turns.held {
            if turns.given != given {
                given = turns.given;
                since = std::time::Instant::now();
            }
            let left = WARP_WAIT.saturating_sub(since.elapsed());
            assert!(
                !left.is_zero(),
                "WARP's turn stayed with one test for {WARP_WAIT:?}: it may wait for a lock or queue this test holds"
            );
            turns = WARP_GIVEN_BACK
                .wait_timeout(turns, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        turns.held = true;
        *turn = Some(WarpTurn);
    });
}
