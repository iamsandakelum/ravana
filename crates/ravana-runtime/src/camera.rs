//! The mouse turning the game's camera itself, one to one, with
//! `RAVANA_MOUSE_CAMERA=1`: Ravana's code stands after the game's look
//! input, the one function both of its player cameras call each frame to
//! fill their look block with the turn the stick asks for, and adds the
//! mouse's turn for the frame to the block's heading and pitch, slowed by
//! the block's zoom as the stick's turn is. While the mouse moves, and in
//! a vehicle for as long as the recentre setting asks, it marks the block
//! as a held stick does, so the vehicles' cameras hold off swinging back.
//! The fill's start and both calls are checked first; on a build Ravana
//! does not know, or one whose look input differs, nothing is changed and
//! the mouse pushes the stick.

use std::sync::atomic::{AtomicUsize, Ordering};

use ravana_core::switches::{Flag, Rule};
use ravana_input::camera::{self, Turn};
use ravana_sys::patch::{self, detour};
use ravana_title::hooks::{
    CAMERA_HELD_AT as HELD_AT, CAMERA_LOOKING as LOOKING, CAMERA_STRENGTH as STRENGTH,
    CAMERA_TURN as TURN, CAMERA_ZOOM as ZOOM, LookInput,
};

/// `RAVANA_MOUSE_CAMERA`, on only when 1 until a run proves it: the mouse
/// turns the game's camera itself.
static MOUSE_CAMERA: Flag = Flag::new("RAVANA_MOUSE_CAMERA", Rule::OnlyIfOne);

/// The fill as it was.
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// The address of the game's frame count, set before the code goes in.
static FRAME_COUNT_AT: AtomicUsize = AtomicUsize::new(0);

/// The address of the engine's clock, set before the code goes in.
static CLOCK_AT: AtomicUsize = AtomicUsize::new(0);

/// The game's look input: a look block, whether the camera is new to it,
/// and two registers more.
type Fill = extern "system" fn(u64, u64, u64, u64) -> u64;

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

/// Writes the two floats `(a, b)` at `address`; whether they went.
fn put_pair(address: usize, (a, b): (f32, f32)) -> bool {
    let mut out = [0_u8; 8];
    out[..4].copy_from_slice(&a.to_le_bytes());
    out[4..].copy_from_slice(&b.to_le_bytes());
    ravana_sys::safe::write(address, &out)
}

/// Whether `block` can be a look block: canonical, past the first 64 KiB
/// and on 16 bytes, as the fill's own stores need.
const fn block_like(block: usize) -> bool {
    block >= 0x1_0000 && block >> 47 == 0 && block.is_multiple_of(16)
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
        if put_pair(block + TURN, (sum(held.0, heading), sum(held.1, pitch))) {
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

/// In place of the game's look input: the fill as it was, then the
/// mouse's turn for the frame added to the block it filled.
extern "system" fn fill(block: u64, first: u64, r8: u64, r9: u64) -> u64 {
    let at = ORIGINAL.load(Ordering::Acquire);
    let original = unsafe { std::mem::transmute::<usize, Fill>(at) };
    let filled = original(block, first, r8, r9);
    if let Ok(block) = usize::try_from(block)
        && block_like(block)
    {
        let frame = word(FRAME_COUNT_AT.load(Ordering::Relaxed));
        let turn = camera::take(block, frame);
        let clock = word(CLOCK_AT.load(Ordering::Relaxed));
        if let Some((heading, pitch)) = apply(block, turn, clock) {
            camera::turned(heading, pitch);
        }
    }
    filled
}

/// Puts Ravana's code after the game's look input in the image at `base`
/// whose executable hashes to `build`, with `RAVANA_MOUSE_CAMERA=1`: the
/// fill and both its calls checked first, nothing changed when one
/// differs. Called before the game runs.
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
    use super::{HELD_AT, LOOKING, STRENGTH, TURN, ZOOM, apply, block_like};
    use ravana_input::camera::Turn;

    /// A look block of the fill's size, on 16 bytes.
    #[repr(C, align(16))]
    struct Block([u8; 0xA0]);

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
        let mut block = Box::new(Block([0; 0xA0]));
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
        let mut still = Box::new(Block([0; 0xA0]));
        let at = std::ptr::from_mut(&mut *still).addr();
        assert_eq!(apply(at, Turn::default(), Some(1)), None);
        assert!(still.0.iter().all(|&byte| byte == 0));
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
