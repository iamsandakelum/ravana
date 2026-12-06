//! The colour ramp sampler's two calls, taken where they are: the one that
//! moves a texture's memory into the processor's window gives, for a
//! texture whose memory is a loaded token, the plain image of its level 0,
//! or 0, which the sampler skips; and the one that makes the layout the
//! sampler reads it through gives that image's plain layout. Each call goes
//! to a stub of a jump that leaves the call's arguments and return as they
//! were.

use std::cell::Cell;

use ravana_graphics::resource::tokens::{self, Layer};

use super::views;

/// The game's functions the two calls reached.
#[derive(Debug, Clone, Copy)]
pub(super) struct RampCalls {
    /// `cpu_address(memory, object) -> address`.
    pub(super) cpu_address: unsafe extern "system" fn(u64, u64) -> u64,
    /// `layout_create(key) -> layout`.
    pub(super) layout_create: unsafe extern "system" fn(u64) -> u64,
}

/// The bytes of an element of the one format the ramp samples, RGBA8.
const ELEMENT: u32 = 4;

thread_local! {
    /// The plain layout of the image the address call last gave on this
    /// thread, for the layout call after it.
    static PLAIN: Cell<Option<usize>> = const { Cell::new(None) };
}

/// In the place of the address call: for memory that is a loaded token,
/// the plain image of its level 0, its plain layout kept for the layout
/// call, or 0 without one; else the game's.
pub(super) fn address(calls: &RampCalls, layer: &Layer, memory: u64, object: u64) -> u64 {
    if !tokens::is_token(memory) {
        PLAIN.set(None);
        return unsafe { (calls.cpu_address)(memory, object) };
    }
    let Some((layout, texels)) = views::plain_of(layer, memory, 0, ELEMENT) else {
        PLAIN.set(None);
        return 0;
    };
    PLAIN.set(Some(layout));
    texels as u64
}

/// In the place of the layout call: the plain layout the address call
/// before it kept on this thread, or the game's.
pub(super) fn layout(calls: &RampCalls, key: u64) -> u64 {
    match PLAIN.take() {
        Some(layout) => layout as u64,
        None => unsafe { (calls.layout_create)(key) },
    }
}
