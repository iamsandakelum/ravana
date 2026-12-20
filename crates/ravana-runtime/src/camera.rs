//! The mouse turning the game's camera itself, one to one, unless
//! `RAVANA_MOUSE_CAMERA=0`: Ravana's code stands after the game's look
//! input, the one function both of its player cameras call each frame to
//! fill their look block with the turn the stick asks for, and adds the
//! mouse's turn for the frame to the block's heading and pitch, slowed by
//! the block's zoom as the stick's turn is, and marks the block as a held
//! stick does while the mouse moves; a block whose look the game holds
//! still, as in a minigame, gets none, and the input system is told. In a vehicle, for as long as the
//! recentre setting asks, code in place of the camera's swing back keeps
//! the camera where the mouse put it, as the swing back's own reset does.
//! The fill's start, both its calls, the swing back's call and its start
//! are checked first; on a build Ravana does not know, or one whose look
//! input differs, nothing is changed and the mouse pushes the stick.

use std::sync::atomic::{AtomicUsize, Ordering};

use ravana_core::switches::{Flag, Rule};
use ravana_input::camera::{self, Turn};
use ravana_sys::patch::{self, detour};
use ravana_title::hooks::{
    CAMERA_FACTORS as FACTORS, CAMERA_HELD_AT as HELD_AT, CAMERA_LOOK_ON as LOOK_ON,
    CAMERA_LOOKING as LOOKING, CAMERA_STRENGTH as STRENGTH, CAMERA_SWING_ANGLES as SWING_ANGLES,
    CAMERA_SWING_COPY as SWING_COPY, CAMERA_SWING_OUTPUT as SWING_OUTPUT,
    CAMERA_SWING_SHARE as SWING_SHARE, CAMERA_SWING_SPRINGS as SWING_SPRINGS, CAMERA_TURN as TURN,
    CAMERA_ZOOM as ZOOM, LookInput,
};

/// `RAVANA_MOUSE_CAMERA`, on unless 0: the mouse turns the game's camera
/// itself.
static MOUSE_CAMERA: Flag = Flag::new("RAVANA_MOUSE_CAMERA", Rule::OnUnlessZero);

/// The fill as it was.
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// The swing back as it is.
static RECENTRE: AtomicUsize = AtomicUsize::new(0);

/// The address of the game's frame count, set before the code goes in.
static FRAME_COUNT_AT: AtomicUsize = AtomicUsize::new(0);

/// The address of the engine's clock, set before the code goes in.
static CLOCK_AT: AtomicUsize = AtomicUsize::new(0);

/// The game's look input: a look block, whether the camera is new to it,
/// and two registers more.
type Fill = extern "system" fn(u64, u64, u64, u64) -> u64;

/// The swing back: its state, whether it resets, and two registers more.
type Recentre = extern "system" fn(u64, u64, u64, u64) -> u64;

/// The `N` bytes at `address`, read through the guarded copy; `None` at no
/// address or when they cannot be read.
fn bytes<const N: usize>(address: usize) -> Option<[u8; N]> {
    let mut out = [0_u8; N];
    (address != 0 && ravana_sys::safe::read(address, &mut out)).then_some(out)
}

/// The word at `address`.
fn word(address: usize) -> Option<u32> {
    bytes::<4>(address).map(u32::from_le_bytes)
}

/// The two floats at `address`.
fn pair(address: usize) -> Option<(f32, f32)> {
    let raw = bytes::<8>(address)?;
    let float = |at: usize| {
        raw.get(at..at + 4)
            .and_then(|four| <[u8; 4]>::try_from(four).ok())
            .map(f32::from_le_bytes)
    };
    Some((float(0)?, float(4)?))
}

/// The pointer at `address`, when it can be one to the game's heap.
fn pointer(address: usize) -> Option<usize> {
    let value = usize::try_from(u64::from_le_bytes(bytes::<8>(address)?)).ok()?;
    (value >= 0x1_0000 && value >> 47 == 0).then_some(value)
}

/// The float at `address`.
fn float(address: usize) -> Option<f32> {
    bytes::<4>(address).map(f32::from_le_bytes)
}

/// Writes the floats `values`, four at most, from `address`; whether they
/// went.
fn put_floats(address: usize, values: &[f32]) -> bool {
    let mut out = [0_u8; 16];
    for (slot, value) in out.as_chunks_mut::<4>().0.iter_mut().zip(values) {
        *slot = value.to_le_bytes();
    }
    let length = values.len().min(4) * 4;
    ravana_sys::safe::write(address, out.get(..length).unwrap_or_default())
}

/// Whether `block` can be a look block: canonical, past the first 64 KiB
/// and on 16 bytes, as the fill's own stores need.
const fn block_like(block: usize) -> bool {
    block >= 0x1_0000 && block >> 47 == 0 && block.is_multiple_of(16)
}

/// Whether the game holds still the look of the camera whose look block is
/// at `block`, as the fill then leaves its turn at nothing: the word at
/// [`LOOK_ON`] is 0, or both of the block's own factors are, or both of its
/// zoom's. A block that cannot be read is not held.
fn held_still(block: usize) -> bool {
    let nothing = |pair: Option<(f32, f32)>| {
        pair.is_some_and(|(heading, pitch)| heading == 0.0 && pitch == 0.0)
    };
    word(block + LOOK_ON) == Some(0)
        || nothing(pair(block + FACTORS))
        || nothing(pair(block + ZOOM))
}

/// Adds `turn` to the look block at `block`, times its zoom, and marks it
/// held when the player looks around, the engine's clock at `clock`: the
/// turn added, in radians, heading and pitch, when it turned.
fn apply(block: usize, turn: Turn, clock: Option<u32>) -> Option<(f32, f32)> {
    let mut added = None;
    if turn.turns()
        && let (Some(zoom), Some(held)) = (pair(block + ZOOM), pair(block + TURN))
    {
        let (heading, pitch) = turn.zoomed(zoom);
        let sum = |held: f32, more: f32| if held.is_finite() { held + more } else { more };
        if put_floats(block + TURN, &[sum(held.0, heading), sum(held.1, pitch)]) {
            added = Some((heading, pitch));
        }
    }
    if turn.looking {
        let _ = ravana_sys::safe::write(block + STRENGTH, &1.0_f32.to_le_bytes());
        if let Some(clock) = clock {
            let _ = ravana_sys::safe::write(block + HELD_AT, &clock.to_le_bytes());
        }
        let _ = ravana_sys::safe::write(block + LOOKING, &[1]);
    }
    added
}

/// Keeps the camera of the swing back at `swing` where it is, as the swing
/// back's own reset does: it hands the camera its own heading and pitch,
/// its heading and pitch springs rest at them and its swing springs at
/// nothing; whether it could.
fn hold(swing: usize) -> bool {
    let (Some(heading_at), Some(pitch_at), Some(output)) = (
        pointer(swing + SWING_ANGLES),
        pointer(swing + SWING_ANGLES + 8),
        pointer(swing + SWING_OUTPUT),
    ) else {
        return false;
    };
    let (Some(heading), Some(pitch)) = (float(heading_at), float(pitch_at)) else {
        return false;
    };
    if !heading.is_finite() || !pitch.is_finite() || !output.is_multiple_of(16) {
        return false;
    }
    let held = [heading, pitch, heading, heading];
    let [swing_heading, swing_pitch, rest_heading, rest_pitch] = SWING_SPRINGS;
    let springs = [
        (swing_heading, 0.0),
        (swing_pitch, 0.0),
        (rest_heading, heading),
        (rest_pitch, pitch),
    ];
    put_floats(output, &held)
        && put_floats(swing + SWING_COPY, &held)
        && springs.iter().all(|&(at, value)| {
            put_floats(swing + at, &[value, 0.0])
                && put_floats(swing + at + 0x10, &[value])
                && put_floats(swing + at + 0x18, &[1.0])
        })
        && put_floats(swing + SWING_SHARE, &[0.0])
}

/// In place of the game's swing back, from its one call: while a vehicle's
/// camera is held, it stays where the mouse put it; otherwise the swing
/// back as it is.
extern "system" fn recentre(swing: u64, reset: u64, r8: u64, r9: u64) -> u64 {
    if reset.to_le_bytes()[0] == 0
        && camera::holds()
        && let Ok(at) = usize::try_from(swing)
        && block_like(at)
        && hold(at)
    {
        return 0;
    }
    let at = RECENTRE.load(Ordering::Acquire);
    let original = unsafe { std::mem::transmute::<usize, Recentre>(at) };
    original(swing, reset, r8, r9)
}

/// In place of the game's look input: the fill as it was, then the
/// mouse's turn for the frame added to the block it filled, unless the
/// game holds that camera's look still, and the camera's turn limit told
/// whether the mouse turned it.
extern "system" fn fill(block: u64, first: u64, r8: u64, r9: u64) -> u64 {
    let at = ORIGINAL.load(Ordering::Acquire);
    let original = unsafe { std::mem::transmute::<usize, Fill>(at) };
    let filled = original(block, first, r8, r9);
    if let Ok(block) = usize::try_from(block)
        && block_like(block)
    {
        let frame = word(FRAME_COUNT_AT.load(Ordering::Relaxed));
        let turn = camera::take(block, frame, held_still(block));
        crate::turn_limit::looked(frame, turn.turns());
        let clock = word(CLOCK_AT.load(Ordering::Relaxed));
        let added = apply(block, turn, clock);
        if let Some((heading, pitch)) = added {
            camera::turned(heading, pitch);
        }
        crate::exposure_cuts::frame(frame, added);
    }
    filled
}

/// Puts Ravana's code after the game's look input and in place of the
/// swing back's call in the image at `base` whose executable hashes to
/// `build`, unless `RAVANA_MOUSE_CAMERA=0`: every part checked first,
/// nothing changed when one differs, and the camera taking the mouse only
/// once both are in. Called before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if !MOUSE_CAMERA.on() {
        return;
    }
    let Some(look): Option<LookInput> = build
        .and_then(ravana_title::hooks::hooks)
        .map(|hooks| hooks.look_input)
    else {
        tracing::info!(target: "host", "this build is unknown to Ravana; the mouse turns the camera through the stick (RAVANA_MOUSE_CAMERA)");
        return;
    };
    if let Some(offset) = look.verify(base, patch::holds) {
        tracing::warn!(target: "host", offset = format_args!("{offset:#x}"), "the game's look input differs from the known build's; the mouse turns the camera through the stick (RAVANA_MOUSE_CAMERA)");
        return;
    }
    FRAME_COUNT_AT.store(base + look.frame_count, Ordering::Release);
    CLOCK_AT.store(base + look.engine_clock, Ordering::Release);
    RECENTRE.store(base + look.recentre(), Ordering::Release);
    let swing = unsafe {
        patch::retarget(
            base + look.recentre_call.0,
            base + look.recentre(),
            recentre as *const () as usize,
        )
    };
    if let Err(error) = swing {
        tracing::warn!(target: "host", %error, "the vehicles' swing back could not be reached; the mouse turns the camera through the stick (RAVANA_MOUSE_CAMERA)");
        return;
    }
    let placed = unsafe {
        detour::detour(
            base + look.fill.offset,
            look.fill.start,
            look.fill.moved,
            fill as *const () as usize,
            &ORIGINAL,
        )
    };
    match placed {
        Ok(()) => {
            camera::hooked();
            tracing::info!(target: "host", "the mouse turns the game's camera itself, one to one (RAVANA_MOUSE_CAMERA)");
        }
        Err(error) => {
            tracing::warn!(target: "host", %error, "the game's look input could not be taken over; the mouse turns the camera through the stick (RAVANA_MOUSE_CAMERA)");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        FACTORS, HELD_AT, LOOK_ON, LOOKING, STRENGTH, SWING_ANGLES, SWING_COPY, SWING_OUTPUT,
        SWING_SHARE, SWING_SPRINGS, TURN, ZOOM, apply, block_like, held_still, hold,
    };
    use ravana_input::camera::Turn;

    /// A look block of the fill's size, on 16 bytes, with room for the
    /// word past it the fill reads.
    #[repr(C, align(16))]
    struct Block([u8; 0x350]);

    impl Block {
        /// The float at `offset`.
        fn float(&self, offset: usize) -> f32 {
            f32::from_le_bytes(self.0[offset..offset + 4].try_into().unwrap())
        }

        /// Sets the float at `offset` to `value`.
        fn set(&mut self, offset: usize, value: f32) {
            self.0[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
    }

    /// A turn is added to the block's own, times its zoom, and the block is
    /// marked held with the clock; a turn of nothing that does not look
    /// leaves it be.
    #[test]
    fn a_turn_is_added_and_marked() {
        let mut block = Box::new(Block([0; 0x350]));
        block.set(TURN, 0.01);
        block.set(TURN + 4, 0.02);
        block.set(ZOOM, 0.5);
        block.set(ZOOM + 4, 1.0);
        let at = std::ptr::from_mut(&mut *block).addr();
        assert!(block_like(at));
        let turn = Turn {
            heading: 0.1,
            pitch: -0.2,
            looking: true,
            zoom_slows: true,
        };
        let added = apply(at, turn, Some(1234)).unwrap();
        assert!((added.0 - 0.05).abs() < 1e-6 && (added.1 + 0.2).abs() < 1e-6);
        assert!((block.float(TURN) - 0.06).abs() < 1e-6);
        assert!((block.float(TURN + 4) + 0.18).abs() < 1e-6);
        assert!((block.float(STRENGTH) - 1.0).abs() < f32::EPSILON);
        assert_eq!(
            u32::from_le_bytes(block.0[HELD_AT..HELD_AT + 4].try_into().unwrap()),
            1234
        );
        assert_eq!(block.0[LOOKING], 1);
        let mut still = Box::new(Block([0; 0x350]));
        let at = std::ptr::from_mut(&mut *still).addr();
        assert_eq!(apply(at, Turn::default(), Some(1)), None);
        assert!(still.0.iter().all(|&byte| byte == 0));
    }

    /// The game holds a camera's look still while the word of its block
    /// is 0, or both its own factors are, or both its zoom's; a block the
    /// game turns, with the word set and a factor of each pair, is not held.
    #[test]
    fn a_block_held_still_is_told() {
        let mut block = Box::new(Block([0; 0x350]));
        block.0[LOOK_ON..LOOK_ON + 4].copy_from_slice(&1_u32.to_le_bytes());
        block.set(FACTORS, 1.0);
        block.set(FACTORS + 4, 0.0);
        block.set(ZOOM, 0.0);
        block.set(ZOOM + 4, 0.5);
        let at = std::ptr::from_mut(&mut *block).addr();
        assert!(!held_still(at));
        block.set(FACTORS, 0.0);
        assert!(held_still(at), "both own factors nothing");
        block.set(FACTORS, 1.0);
        block.set(ZOOM + 4, 0.0);
        assert!(held_still(at), "both zoom factors nothing");
        block.set(ZOOM + 4, 0.5);
        block.0[LOOK_ON..LOOK_ON + 4].copy_from_slice(&0_u32.to_le_bytes());
        assert!(held_still(at), "the word nothing");
    }

    /// A swing back of the game's size, on 16 bytes.
    #[repr(C, align(16))]
    struct Swing([u8; 0x180]);

    /// Holding a swing back hands its camera its own heading and pitch,
    /// rests its heading and pitch springs at them and its swing springs at
    /// nothing, and clears its share; one whose pointers are not there is
    /// left be.
    #[test]
    fn a_held_swing_back_keeps_the_camera() {
        #[repr(C, align(16))]
        struct Out([f32; 4]);
        let angles = Box::new([0.75_f32, -0.25]);
        let mut out = Box::new(Out([9.0; 4]));
        let mut swing = Box::new(Swing([0x55; 0x180]));
        let put = |swing: &mut Swing, at: usize, value: usize| {
            swing.0[at..at + 8].copy_from_slice(&u64::try_from(value).unwrap().to_le_bytes());
        };
        let heading_at = std::ptr::from_ref(&angles[0]).addr();
        put(&mut swing, SWING_ANGLES, heading_at);
        put(&mut swing, SWING_ANGLES + 8, heading_at + 4);
        put(
            &mut swing,
            SWING_OUTPUT,
            std::ptr::from_mut(&mut *out).addr(),
        );
        let at = std::ptr::from_mut(&mut *swing).addr();
        assert!(hold(at));
        assert_eq!(out.0, [0.75, -0.25, 0.75, 0.75]);
        let float =
            |swing: &Swing, at: usize| f32::from_le_bytes(swing.0[at..at + 4].try_into().unwrap());
        assert!((float(&swing, SWING_COPY) - 0.75).abs() < f32::EPSILON);
        assert!((float(&swing, SWING_COPY + 4) + 0.25).abs() < f32::EPSILON);
        for (spring, value) in SWING_SPRINGS.into_iter().zip([0.0, 0.0, 0.75, -0.25]) {
            assert!((float(&swing, spring) - value).abs() < f32::EPSILON);
            assert!(float(&swing, spring + 4).abs() < f32::EPSILON);
            assert!((float(&swing, spring + 0x10) - value).abs() < f32::EPSILON);
            assert!((float(&swing, spring + 0x18) - 1.0).abs() < f32::EPSILON);
        }
        assert!(float(&swing, SWING_SHARE).abs() < f32::EPSILON);
        let mut empty = Box::new(Swing([0; 0x180]));
        assert!(!hold(std::ptr::from_mut(&mut *empty).addr()));
        assert!(empty.0.iter().all(|&byte| byte == 0));
    }

    /// Only an address that can be a look block counts.
    #[test]
    fn blocks_are_canonical_and_aligned() {
        assert!(block_like(0x2_0000_0010));
        assert!(!block_like(0x2_0000_0018));
        assert!(!block_like(0x8000));
        assert!(!block_like(0xFFFF_8000_0000_0000));
    }
}
