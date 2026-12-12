//! The game's frame loop taken over for NVIDIA Reflex
//! (`ravana_graphics::reflex`), on an NVIDIA card with `RAVANA_REFLEX` on
//! and the build Ravana knows: code put in the place of the update
//! thread's in-game tick runs the driver's sleep and numbers the tick's
//! frame before it and ends its simulation after it, and code put in the
//! place of the render thread's frame token post hands the frame's number
//! on to the submit thread before the post. Each function is still run as
//! it was. Either function not taken over leaves the boost alone, with no
//! sleep.

use std::sync::atomic::{AtomicUsize, Ordering};

use ravana_graphics::reflex;
use ravana_sys::patch::{self, detour};

/// The in-game tick as it was.
static TICK: AtomicUsize = AtomicUsize::new(0);

/// The frame token post as it was.
static POST: AtomicUsize = AtomicUsize::new(0);

/// The in-game tick: the state object in, a word out.
type Tick = extern "system" fn(usize) -> usize;

/// The frame token post: the token in, a word out.
type Post = extern "system" fn(u64) -> u64;

/// In place of the in-game tick: the driver's sleep and the simulation's
/// start, the tick as it was, then the simulation's end.
extern "system" fn ticking(state: usize) -> usize {
    let original = unsafe { std::mem::transmute::<usize, Tick>(TICK.load(Ordering::Acquire)) };
    reflex::tick_begins();
    let result = original(state);
    reflex::tick_ends();
    result
}

/// In place of the render thread's frame token post: the frame's number
/// handed on with `token`, then the post as it was.
extern "system" fn posting(token: u64) -> u64 {
    let original = unsafe { std::mem::transmute::<usize, Post>(POST.load(Ordering::Acquire)) };
    reflex::frame_posted(token);
    original(token)
}

/// Puts code in the place of the in-game tick and the frame token post in
/// the image at `base` whose executable hashes to `build`, each start
/// checked first, on an NVIDIA card with `RAVANA_REFLEX` on; each placed
/// is told to Reflex, both placed said once, and one not placed said with
/// what it leaves. Called before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if !reflex::wanted() || !ravana_graphics::host::nvidia_card() {
        return;
    }
    let Some(frame_loop) = build
        .and_then(ravana_title::hooks::hooks)
        .map(|hooks| hooks.frame_loop)
    else {
        tracing::info!(target: "host", "this build's frame loop is unknown to Ravana; NVIDIA Reflex runs its boost alone");
        return;
    };
    let places: [(usize, &AtomicUsize, fn()); 2] = [
        (ticking as *const () as usize, &TICK, reflex::ticks_hooked),
        (posting as *const () as usize, &POST, reflex::posts_hooked),
    ];
    let mut taken = 0;
    for ((name, function), (hook, original, placed)) in
        frame_loop.functions().into_iter().zip(places)
    {
        if !patch::holds(base + function.offset, function.start) {
            tracing::warn!(target: "host", name, offset = format_args!("{:#x}", function.offset), "a function of the game's frame loop differs from the known build's; NVIDIA Reflex runs its boost alone");
            continue;
        }
        match unsafe {
            detour::detour(
                base + function.offset,
                function.start,
                function.moved,
                hook,
                original,
            )
        } {
            Ok(()) => {
                placed();
                taken += 1;
            }
            Err(error) => {
                tracing::warn!(target: "host", name, %error, "a function of the game's frame loop could not be taken over; NVIDIA Reflex runs its boost alone");
            }
        }
    }
    if taken == places.len() {
        tracing::info!(target: "host", "the game's in-game tick and frame token post are taken over for NVIDIA Reflex's sleep and markers");
    }
}
