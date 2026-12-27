//! The video player's write-back of a decoded set of planes, heard for the
//! texture registry: code put in the function's place runs it as it was,
//! then reads the player and tells graphics
//! (`ravana_graphics::resource::locks`) each plane of the set just written,
//! by its address moved from the pager's processor window to its card
//! window, where the textures of the planes lie, so their copies are filled
//! again. A player with no plane textures of its own, one that is not
//! playing, or a set number past the player's sets is passed by. With
//! `RAVANA_VIDEO_WRITEBACK` (on unless 0) or while the registry serves
//! slots, as `locks::video_writebacks` says: the decoder writes through the
//! processor window, which the write log does not watch, so without it a
//! screen in the world showed a new frame only at the look every eighth
//! frame.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use ravana_graphics::resource::locks;
use ravana_title::hooks::{
    PLANE_BYTES, PLANES, PLAYER_OWN_TEXTURES, PLAYER_PLANES, PLAYER_SET, PLAYER_STATE, PLAYING,
    SET_BYTES, SETS,
};

/// The function as it was.
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// Where the pager keeps window A's base, the windows' size and window
/// B's base, each eight bytes.
static WINDOWS: OnceLock<[usize; 3]> = OnceLock::new();

/// The `N` bytes of the game's at `at`, read through the guarded copy;
/// zeros where they cannot be read.
fn bytes<const N: usize>(at: usize) -> [u8; N] {
    let mut out = [0_u8; N];
    if !ravana_sys::safe::read(at, &mut out) {
        out = [0; N];
    }
    out
}

/// `address` in the pager's window A moved to window B, as the pager's
/// globals give them; as it is outside window A or before they are known.
fn window_b(address: u64) -> u64 {
    let Some(&[a, size, b]) = WINDOWS.get() else {
        return address;
    };
    let (a, size, b) = (
        u64::from_le_bytes(bytes::<8>(a)),
        u64::from_le_bytes(bytes::<8>(size)),
        u64::from_le_bytes(bytes::<8>(b)),
    );
    if (a..a.saturating_add(size)).contains(&address) {
        address - a + b
    } else {
        address
    }
}

/// The planes of the set the player at `player` has just written, each
/// with its address in window B; none for a player with no plane textures
/// of its own, one not playing, or a set past its sets.
fn planes_of(player: usize) -> Vec<u64> {
    if bytes::<1>(player + PLAYER_OWN_TEXTURES)[0] != 0
        || bytes::<1>(player + PLAYER_STATE)[0] != PLAYING
    {
        return Vec::new();
    }
    let set = u32::from_le_bytes(bytes::<4>(player + PLAYER_SET));
    if set >= SETS {
        return Vec::new();
    }
    let first = player + PLAYER_PLANES + SET_BYTES * set as usize;
    (0..PLANES)
        .filter_map(|plane| {
            let at = first + PLANE_BYTES * plane;
            let pointer = u64::from_le_bytes(bytes::<8>(at));
            let allocated = u32::from_le_bytes(bytes::<4>(at + 8));
            (pointer != 0 && allocated != 0).then(|| window_b(pointer))
        })
        .collect()
}

/// The code put in the place of the write-back: the function as it was,
/// its other argument registers passed on and its answer passed back, then
/// each plane the player at `player` wrote told to graphics.
extern "system" fn writeback(player: u64, second: u64, third: u64, fourth: u64) -> u64 {
    let at = ORIGINAL.load(Ordering::Acquire);
    let function =
        unsafe { std::mem::transmute::<usize, extern "system" fn(u64, u64, u64, u64) -> u64>(at) };
    let answer = function(player, second, third, fourth);
    if let Ok(player) = usize::try_from(player) {
        for address in planes_of(player) {
            locks::video_written(address);
        }
    }
    answer
}

/// Puts code in the place of the player's write-back in the image at
/// `base`, whose executable hashes to `build`, when write-backs fill the
/// planes again and Ravana knows the build: the start checked first, not
/// taken over when it differs, said. Called before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if !locks::video_writebacks() {
        return;
    }
    let Some(hooks) = build.and_then(ravana_title::hooks::hooks) else {
        tracing::info!(target: "d3d12", "the video player is unknown for this build; video planes are looked at as before");
        return;
    };
    let table = hooks.video_planes;
    if let Some(offset) = table.verify(base, ravana_sys::patch::holds) {
        tracing::warn!(target: "d3d12", offset = format_args!("{offset:#x}"), "the video player's write-back is not as this build has it; video planes are looked at as before");
        return;
    }
    let pager = hooks.stream_pager;
    let _ = WINDOWS.set([
        base + pager.window_a,
        base + pager.window_size,
        base + pager.window_b,
    ]);
    let function = table.writeback;
    let placed = unsafe {
        ravana_sys::patch::detour::detour(
            base + function.offset,
            function.start,
            function.moved,
            writeback as *const () as usize,
            &ORIGINAL,
        )
    };
    match placed {
        Ok(()) => {
            tracing::info!(target: "d3d12", "video planes are filled again at each write-back of the player");
        }
        Err(error) => {
            tracing::warn!(target: "d3d12", %error, "the video player's write-back could not be taken over; video planes are looked at as before");
        }
    }
}
