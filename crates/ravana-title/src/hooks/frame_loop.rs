//! The game's frame loop where its threads hand a frame on: the update
//! thread's in-game tick, which makes a frame's simulation, and the render
//! thread's posting of a frame's token item to the submit thread, which
//! begins the frame there. The frame heaps' flip between them is the heap's
//! own statement ([`super::HeapEvents::flip`]).

use super::Function;

/// The two functions of the frame loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameLoop {
    /// `ingame_tick(state)`: one frame of the game in play, on the update
    /// thread, called by its state machine with the state object alone.
    /// It runs the tick's jobs, the pads read among them, then the game's
    /// update, waits for the render thread to finish the frame before,
    /// flips the frame heaps and builds the frame's draws; when the state
    /// changes it goes on to the state's change instead. The loading
    /// screen does not come through it.
    pub tick: Function,
    /// `post_frame_token(token)`: the render thread, as it begins each of
    /// its frames, posts the frame's token item to the submit thread.
    /// `token` is 0 for a frame whose record has none, which the submit
    /// thread then runs as the origin event's wait; a record shown again
    /// passes its token, and its item waits for nothing.
    pub post_token: Function,
}

/// Build 1.0.2.1's: the tick's `push rsi` and `sub rsp, 30h`; the post's
/// `sub rsp, 58h` and its load of the frame index, relative to `rip`.
pub(super) const FRAME_LOOP_1_0_2_1: FrameLoop = FrameLoop {
    tick: Function {
        offset: 0x81_2620,
        start: &[0x56, 0x48, 0x83, 0xEC, 0x30],
        moved: &[],
    },
    post_token: Function {
        offset: 0x248_44D0,
        start: &[
            0x48, 0x83, 0xEC, 0x58, 0x48, 0x8B, 0x05, 0x2D, 0x9E, 0x86, 0x04,
        ],
        moved: &[7],
    },
};

impl FrameLoop {
    /// The functions code is put in the place of, each with its name for
    /// the log.
    pub fn functions(&self) -> [(&'static str, Function); 2] {
        [
            ("in-game tick", self.tick),
            ("frame token post", self.post_token),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::FRAME_LOOP_1_0_2_1;

    /// The end of build 1.0.2.1's code, as an offset from the image's base.
    const CODE_END: usize = 0x5F4_1000;

    /// Both functions lie in the code apart, each start whole instructions
    /// a jump fits in, the post's moved displacement inside its start.
    #[test]
    fn the_frame_loop_lies_in_the_code() {
        let functions = FRAME_LOOP_1_0_2_1.functions();
        for (_, function) in functions {
            assert!(function.offset < CODE_END);
            assert!((5..=19).contains(&function.start.len()));
            assert!(
                function
                    .moved
                    .iter()
                    .all(|&at| at + 4 <= function.start.len())
            );
        }
        assert_ne!(functions[0].1.offset, functions[1].1.offset);
        assert_eq!(FRAME_LOOP_1_0_2_1.post_token.moved, &[7]);
    }
}
