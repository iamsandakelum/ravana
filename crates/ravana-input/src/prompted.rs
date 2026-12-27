//! Prompts the game draws that move the mouse: a prompt for the camera's
//! look while the player flies names a drone's turn, which reads the look
//! on the right stick while the camera the game turns behind the drone
//! never shows. From that prompt until the player leaves the pilot's seat,
//! the mouse pushes the right stick there rather than fly the left one or
//! turn that camera.

use std::sync::atomic::{AtomicBool, Ordering};

use crate::layer::{Layer, Stack};

/// The hash of the name of the camera's left and right look,
/// `INPUT_LOOK_LR`.
pub const LOOK_LR: u32 = 0xa987_235f;

/// Whether the game drew a prompt for its look while the player flew,
/// since the player last left the pilot's seat.
static LOOK_FLYING: AtomicBool = AtomicBool::new(false);

/// Notes that the game drew a prompt for `input`: the look's, while the
/// player flies, holds the mouse on the right stick ([`look_flying`]).
pub fn drawn(input: u32) {
    if input == LOOK_LR && flying(crate::context::current().0.stack) && !look_flying() {
        LOOK_FLYING.store(true, Ordering::Release);
        tracing::info!(target: "input", "the game prompts its look as a control while flying, as a drone's turn; the mouse pushes the right stick until the pilot's seat is left");
    }
}

/// Whether the mouse pushes the right stick for a drone's turn the game
/// prompted while the player flies; told for `stack`, the situation in
/// effect, where leaving the pilot's seat lets it go.
pub(crate) fn look_flying_in(stack: Stack) -> bool {
    if flying(stack) {
        return look_flying();
    }
    if LOOK_FLYING.swap(false, Ordering::AcqRel) {
        tracing::info!(target: "input", "the pilot's seat is left; the mouse flies again where it did");
    }
    false
}

/// Whether the game prompted its look while the player flew.
fn look_flying() -> bool {
    LOOK_FLYING.load(Ordering::Acquire)
}

/// Whether `stack` is the pilot's seat.
const fn flying(stack: Stack) -> bool {
    matches!(stack, Stack::Base(Layer::Aircraft, _))
}

#[cfg(test)]
mod tests {
    use super::{LOOK_FLYING, LOOK_LR, look_flying_in};
    use crate::layer::{Layer, Stack};
    use std::sync::atomic::Ordering;

    /// The look's hash is its name's, by the game's hash of names.
    #[test]
    fn the_look_is_named() {
        let mut hash: u32 = 0;
        for byte in "input_look_lr".bytes() {
            hash = hash.wrapping_add(u32::from(byte));
            hash = hash.wrapping_add(hash << 10);
            hash ^= hash >> 6;
        }
        hash = hash.wrapping_add(hash << 3);
        hash ^= hash >> 11;
        hash = hash.wrapping_add(hash << 15);
        assert_eq!(LOOK_LR, hash);
    }

    /// A drone's turn holds the mouse while flying and lets it go once the
    /// pilot's seat is left.
    #[test]
    fn the_seat_left_lets_the_turn_go() {
        LOOK_FLYING.store(true, Ordering::Release);
        assert!(look_flying_in(Stack::Base(Layer::Aircraft, None)));
        assert!(!look_flying_in(Stack::Base(Layer::OnFoot, None)));
        assert!(!look_flying_in(Stack::Base(Layer::Aircraft, None)));
    }
}
