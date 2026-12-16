//! The game's three pools of the objects its worker threads take, made at
//! start from the sizes its configuration gives, each twice as large unless
//! `RAVANA_POOL_ROOM=0`, below the most its free list can number. A worker
//! finding a pool full stops the game at an assertion: a play session
//! ended so, seven workers at once, 27 minutes in. Ravana's function takes
//! the place of the calls asking each pool's size, calls the game's lookup
//! and grows its answer; a line every ten seconds tells each pool's objects
//! in use, the most since the start and its room, so a pool that fills
//! with time shows apart from one that only peaks. Build 1.0.2.1 only:
//! each call and the name it asks for are checked before anything is
//! written.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use ravana_core::switches::{Flag, Rule};
use ravana_sys::patch;

/// Whether the pools are made larger than the game's configuration asks:
/// `RAVANA_POOL_ROOM`, on unless 0.
static POOL_ROOM: Flag = Flag::new("RAVANA_POOL_ROOM", Rule::OnUnlessZero);

/// The game's lookup of a pool's size by the hash of its name: its table's
/// buckets, their count, the hash and the size where none is set.
const LOOKUP: usize = 0x50C_EF40;

/// The first bytes of [`LOOKUP`].
const LOOKUP_START: [u8; 6] = [0x85, 0xD2, 0x74, 0x2A, 0x41, 0x89];

/// The bytes of `mov r8d`, which names the hash a size is asked for.
const NAMES: [u8; 2] = [0x41, 0xB8];

/// Where a pool keeps how many objects it holds room for.
const ROOM_AT: usize = 0xC;

/// Where a pool counts its objects in use.
const USED_AT: usize = 0x10;

/// The most objects a pool may hold: its free list numbers them in 17
/// bits, and 0x1FFFE marks it empty.
const MOST: u32 = 0x1_FFF0;

/// How many times the size its configuration asks for a pool takes.
const TIMES: u32 = 2;

/// A pool of the game's worker objects.
struct Pool {
    /// The call asking its size.
    call: usize,
    /// The `mov r8d` naming its hash before the call.
    names: usize,
    /// The hash of its name.
    hash: u32,
    /// The global holding it once made.
    global: usize,
    /// The bytes of each of its objects.
    bytes: u32,
}

/// The pools, in the order the game makes them.
const POOLS: [Pool; 3] = [
    Pool {
        call: 0x5AB_B940,
        names: 0x5AB_B92D,
        hash: 0x1EFC_75E3,
        global: 0x98F_14D0,
        bytes: 0xC0,
    },
    Pool {
        call: 0x5AB_BA40,
        names: 0x5AB_BA2D,
        hash: 0xDA79_3F18,
        global: 0x98F_14D8,
        bytes: 0x220,
    },
    Pool {
        call: 0x5AB_BE40,
        names: 0x5AB_BE2D,
        hash: 0x89FD_A7D2,
        global: 0x98F_14E0,
        bytes: 0xE0,
    },
];

/// The game's lookup, as [`LOOKUP`] in the image.
type Lookup = extern "system" fn(usize, u32, u32, u32) -> u32;

/// The address of the game's lookup, once placed.
static LOOKUP_AT: AtomicUsize = AtomicUsize::new(0);

/// The image's base, once the line may read the pools.
static BASE: AtomicUsize = AtomicUsize::new(0);

/// The most objects each pool held in use at a line, in [`POOLS`]' order.
static PEAKS: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];

/// The size its configuration asked for each pool, in [`POOLS`]' order.
static ASKED: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];

/// The objects a pool whose configuration asks for `asked` holds room for:
/// [`TIMES`] as many, at most [`MOST`], and never fewer than asked.
const fn grown(asked: u32) -> u32 {
    let wanted = asked.saturating_mul(TIMES);
    let most = if asked > MOST { asked } else { MOST };
    if wanted > most { most } else { wanted }
}

/// In place of the game's lookup at the calls making the pools: its
/// answer, grown for the pools known, and noted.
extern "system" fn sized(buckets: usize, count: u32, hash: u32, fallback: u32) -> u32 {
    let at = LOOKUP_AT.load(Ordering::Acquire);
    let lookup = unsafe { std::mem::transmute::<usize, Lookup>(at) };
    let asked = lookup(buckets, count, hash, fallback);
    let Some(place) = POOLS.iter().position(|pool| pool.hash == hash) else {
        return asked;
    };
    let room = grown(asked);
    if let Some(noted) = ASKED.get(place) {
        noted.store(asked, Ordering::Relaxed);
    }
    let bytes = POOLS.get(place).map_or(0, |pool| pool.bytes);
    tracing::info!(target: "host", hash = format_args!("{hash:#010x}"), bytes, asked, room, "a pool of the game's worker objects is made larger than its configuration asks (RAVANA_POOL_ROOM)");
    room
}

/// The `u32` at `address` of the game's memory, none where it cannot be
/// read.
fn word(address: usize) -> Option<u32> {
    let mut bytes = [0_u8; 4];
    ravana_sys::safe::read(address, &mut bytes).then(|| u32::from_le_bytes(bytes))
}

/// The pointer at `address` of the game's memory, none where it cannot be
/// read or holds none.
fn pointer(address: usize) -> Option<usize> {
    let mut bytes = [0_u8; 8];
    ravana_sys::safe::read(address, &mut bytes)
        .then(|| u64::from_le_bytes(bytes))
        .and_then(|value| usize::try_from(value).ok())
        .filter(|&value| value >= 0x1_0000)
}

/// One pool's objects in use, the most at a line since the start and its
/// room, as `used/most/room`, or `-` before the game made it.
fn told(base: usize, place: usize, pool: &Pool) -> String {
    let Some(made) = pointer(base + pool.global) else {
        return String::from("-");
    };
    let (Some(used), Some(room)) = (word(made + USED_AT), word(made + ROOM_AT)) else {
        return String::from("-");
    };
    let most = PEAKS.get(place).map_or(used, |peak| {
        peak.fetch_max(used, Ordering::Relaxed).max(used)
    });
    format!("{used}/{most}/{room}")
}

/// Tells, with the line on the process's memory, each pool's objects in
/// use, the most since the start and its room, by the bytes of its
/// objects, once the pools may be read.
pub(crate) fn tell() {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return;
    }
    let [small, large, middle] = [0, 1, 2].map(|place| {
        POOLS
            .get(place)
            .map_or_else(|| String::from("-"), |pool| told(base, place, pool))
    });
    let asked = ASKED.each_ref().map(|asked| asked.load(Ordering::Relaxed));
    tracing::info!(target: "host", objects_192 = %small, objects_544 = %large, objects_224 = %middle, asked = ?asked, grown = POOL_ROOM.on(), "the game's pools of its worker objects, by the bytes of each: in use, the most in use since the start and the room, and the sizes their configuration asked (RAVANA_POOL_ROOM)");
}

/// Puts Ravana's function in place of the calls asking the pools' sizes
/// in the image at `base` whose executable hashes to `build`, unless
/// `RAVANA_POOL_ROOM=0`, and lets the line read the pools of a known
/// build either way: every call and the hash it names checked first, a
/// pool whose call differs left as the game makes it. Called before the
/// game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if build.and_then(ravana_title::hooks::hooks).is_none() {
        return;
    }
    BASE.store(base, Ordering::Release);
    if !POOL_ROOM.on() {
        return;
    }
    if !patch::holds(base + LOOKUP, &LOOKUP_START) {
        tracing::warn!(target: "host", "the game's pool size lookup differs from the known build's; its pools keep the sizes their configuration asks (RAVANA_POOL_ROOM)");
        return;
    }
    LOOKUP_AT.store(base + LOOKUP, Ordering::Release);
    let hook = sized as *const () as usize;
    for pool in &POOLS {
        let mut names = NAMES.to_vec();
        names.extend_from_slice(&pool.hash.to_le_bytes());
        if !patch::holds(base + pool.names, &names) {
            tracing::warn!(target: "host", hash = format_args!("{:#010x}", pool.hash), "a pool's size call differs from the known build's; it keeps the size its configuration asks (RAVANA_POOL_ROOM)");
            continue;
        }
        if let Err(error) = unsafe { patch::retarget(base + pool.call, base + LOOKUP, hook) } {
            tracing::warn!(target: "host", hash = format_args!("{:#010x}", pool.hash), %error, "a pool's size call could not be taken; it keeps the size its configuration asks (RAVANA_POOL_ROOM)");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{MOST, grown};

    /// A pool takes twice the size asked, at most what its free list can
    /// number, and never less than asked.
    #[test]
    fn pools_take_twice_the_size_asked() {
        assert_eq!(grown(0), 0);
        assert_eq!(grown(1), 2);
        assert_eq!(grown(20_000), 40_000);
        assert_eq!(grown(MOST / 2 + 1), MOST);
        assert_eq!(grown(MOST), MOST);
        assert_eq!(grown(MOST + 5), MOST + 5);
    }
}
